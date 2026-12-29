//! The hardware register bus: routes guest accesses in the register windows to devices.
//!
//! Devices that are not modelled yet fall through to a plain byte store, and the first access to
//! each such register is logged, which is how the next missing piece shows up.

use crate::dsp::Dsp;
use crate::exi::Exi;
use sb4_gx::{CommandStream, Marker};
use crate::ipc::Ipc;
use crate::irq::cause;
use crate::timers::Event;
use crate::{Machine, log_at};
use sb4_runtime::clock;
use sb4_runtime::mem::Hardware;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// One video field at 59.94 Hz, in nanoseconds of the guest's clock.
pub const FIELD_NANOS: u64 = 16_683_350;
const LINES_PER_FIELD: u32 = 263;

/// A block of big-endian registers addressed by byte.
struct Regs<const N: usize>([u8; N]);

impl<const N: usize> Regs<N> {
    fn read(&self, offset: u32, size: u32) -> u32 {
        (0..size).fold(0, |acc, i| acc << 8 | *self.0.get((offset + i) as usize).unwrap_or(&0) as u32)
    }
    fn write(&mut self, offset: u32, size: u32, value: u32) {
        for i in 0..size {
            if let Some(byte) = self.0.get_mut((offset + i) as usize) {
                *byte = (value >> (8 * (size - 1 - i))) as u8;
            }
        }
    }
}

/// Video interface: the game programs display timing here and gets an interrupt per field.
pub struct Vi {
    regs: Regs<0x80>,
    odd_field: bool,
    /// The guest time the field being shown started at.
    field_start: u64,
}

impl Vi {
    const DI0: u32 = 0x30;
    const STATUS: u32 = 1 << 31;
    const ENABLE: u32 = 1 << 28;

    fn new() -> Vi {
        Vi { regs: Regs([0; 0x80]), odd_field: false, field_start: clock::now() }
    }

    fn interrupt_line(&self) -> bool {
        (0..4).any(|i| {
            let di = self.regs.read(Vi::DI0 + 4 * i, 4);
            di & Vi::STATUS != 0 && di & Vi::ENABLE != 0
        })
    }

    fn current_line(&self) -> u32 {
        let elapsed = clock::now().saturating_sub(self.field_start);
        let line = elapsed * LINES_PER_FIELD as u64 / FIELD_NANOS;
        1 + (line as u32).min(LINES_PER_FIELD - 1)
    }

    fn read(&self, offset: u32, size: u32) -> u32 {
        // Vertical and horizontal beam position.
        let mut live = Regs([0u8; 4]);
        live.write(0, 2, self.current_line());
        live.write(2, 2, 1);
        if (0x2C..0x30).contains(&offset) {
            return live.read(offset - 0x2C, size);
        }
        self.regs.read(offset, size)
    }

    fn write(&mut self, offset: u32, size: u32, value: u32) {
        self.regs.write(offset, size, value);
    }

    /// Start of a field: raises the display interrupts the game enabled. With two enabled
    /// (interlaced timing) they alternate; with one (progressive) it fires every field.
    fn begin_field(&mut self) {
        self.odd_field = !self.odd_field;
        self.field_start = clock::now();
        let enabled = |vi: &Vi, i: u32| vi.regs.read(Vi::DI0 + 4 * i, 4) & Vi::ENABLE != 0;
        let which = if enabled(self, 1) && self.odd_field { 1 } else { 0 };
        if enabled(self, which) {
            let di = self.regs.read(Vi::DI0 + 4 * which, 4);
            self.regs.write(Vi::DI0 + 4 * which, 4, di | Vi::STATUS);
        }
    }
}

/// The Hollywood chip's own registers: interrupt flags, IPC, timer, general-purpose I/O.
pub struct Hollywood {
    irq_flags: u32,
    irq_mask: u32,
    pub ipc: Ipc,
    regs: Regs<0x400>,
}

impl Hollywood {
    const IRQ_IPC: u32 = 1 << 30;

    fn interrupt_line(&self) -> bool {
        self.irq_flags & self.irq_mask != 0
    }
}

/// Audio interface: stream control and a sample counter the OS uses to measure the clock.
struct Ai {
    control: u32,
    regs: Regs<0x20>,
    /// The guest time the sample counter started from.
    counting_since: Option<u64>,
}

impl Ai {
    const PLAYING: u32 = 1 << 0;
    const RATE_48K: u32 = 1 << 1;
    const INT_MASK: u32 = 1 << 2;
    const INT: u32 = 1 << 3;
    const COUNTER_RESET: u32 = 1 << 5;
    /// Set when the DSP side runs at 32 kHz (otherwise 48 kHz).
    const DSP_32K: u32 = 1 << 6;

    fn sample_count(&self) -> u32 {
        let rate = if self.control & Ai::RATE_48K != 0 { 48_000 } else { 32_000 };
        self.counting_since.map_or(0, |t| (clock::now().saturating_sub(t) as u128 * rate / 1_000_000_000) as u32)
    }

    fn dsp_sample_rate(&self) -> u32 {
        if self.control & Ai::DSP_32K != 0 { 32_000 } else { 48_000 }
    }

    fn write_control(&mut self, value: u32) {
        let int = self.control & Ai::INT & !value;
        if value & Ai::COUNTER_RESET != 0 || (value & Ai::PLAYING != 0 && self.control & Ai::PLAYING == 0) {
            self.counting_since = (value & Ai::PLAYING != 0).then(clock::now);
        }
        if value & Ai::PLAYING == 0 {
            self.counting_since = None;
        }
        self.control = (value & !(Ai::INT | Ai::COUNTER_RESET)) | int;
    }

    fn interrupt_line(&self) -> bool {
        self.control & Ai::INT != 0 && self.control & Ai::INT_MASK != 0
    }
}

/// The graphics processor as the CPU sees it: the command pipe, the command processor's FIFO
/// bookkeeping, and the pixel engine's interrupt and token registers.
pub struct Graphics {
    pub stream: CommandStream,
    cp: Regs<0x80>,
    pe: Regs<0x100>,
    /// The FIFO the game set up (physical addresses; the end register holds the buffer's last
    /// word), where the next pipe write lands, and whether that pointer has wrapped from the
    /// end back to the base since the game last set it.
    fifo_base: u32,
    fifo_end: u32,
    fifo_write: u32,
    fifo_wrapped: bool,
    token: u16,
    /// Pixel-engine interrupt control: bits 0/1 enable token/finish, bits 2/3 are their flags.
    pe_control: u16,
}

impl Graphics {
    const PE_TOKEN_ENABLE: u16 = 1 << 0;
    const PE_FINISH_ENABLE: u16 = 1 << 1;
    const PE_TOKEN: u16 = 1 << 2;
    const PE_FINISH: u16 = 1 << 3;

    fn new() -> Self {
        Graphics {
            stream: CommandStream::new(),
            cp: Regs([0; 0x80]),
            pe: Regs([0; 0x100]),
            fifo_base: 0,
            fifo_end: 0,
            fifo_write: 0,
            fifo_wrapped: false,
            token: 0,
            pe_control: 0,
        }
    }

    /// The pipe feeds the graphics processor: the command processor's link bit (control
    /// register bit 4) is set while the CPU's FIFO is the one the GPU reads. GX clears it to
    /// point the pipe at a display list being built. Before GX sets up its FIFO nothing is
    /// linked yet, but nothing writes the pipe either.
    fn gp_linked(&self) -> bool {
        self.cp.read(0x02, 2) & 0x10 != 0 || self.fifo_write == 0
    }

    /// The wrap flag in the processor interface's write-pointer register, where this console's
    /// GX reads it (`(pointer >> 29) & 1`); `GXEndDisplayList` returns 0 for a list that wrapped.
    const FIFO_WRAPPED: u32 = 0x2000_0000;

    /// Moves the write pointer past `bytes` written bytes. The hardware writes the FIFO in
    /// 32-byte blocks up to and including the block holding the end register's word, then
    /// continues at the base and raises the wrap flag.
    fn advance_fifo(&mut self, bytes: u32) {
        let old = self.fifo_write;
        self.fifo_write = old.wrapping_add(bytes);
        let limit = (self.fifo_end & !0x1F).wrapping_add(32);
        if self.fifo_end > self.fifo_base && old < limit && self.fifo_write >= limit {
            self.fifo_write = self.fifo_base + (self.fifo_write - limit);
            self.fifo_wrapped = true;
        }
    }

    fn fifo_write_register(&self) -> u32 {
        self.fifo_write | if self.fifo_wrapped { Self::FIFO_WRAPPED } else { 0 }
    }

    fn set_fifo_write_register(&mut self, value: u32) {
        self.fifo_write = value & !Self::FIFO_WRAPPED;
        self.fifo_wrapped = false;
    }

    fn cp_read(&self, offset: u32, size: u32) -> u32 {
        // Commands are consumed as they are written, so the reader has always caught up.
        let pointer = self.fifo_write & 0x03FF_FFFF;
        let (low, high) = (pointer & 0xFFFF, pointer >> 16);
        match offset {
            // Status: reader idle and command processor idle.
            0x00 => 0x000C,
            0x30 | 0x32 => 0, // read/write distance
            0x34 | 0x38 => low,
            0x36 | 0x3A => high,
            _ => self.cp.read(offset, size),
        }
    }

    fn pe_read(&self, offset: u32, size: u32) -> u32 {
        match offset {
            0x0A => self.pe_control as u32,
            0x0E => self.token as u32,
            _ => self.pe.read(offset, size),
        }
    }

    fn pe_write(&mut self, offset: u32, size: u32, value: u32) {
        if offset == 0x0A {
            let value = value as u16;
            let flags = self.pe_control & (Graphics::PE_TOKEN | Graphics::PE_FINISH) & !value;
            self.pe_control = (value & (Graphics::PE_TOKEN_ENABLE | Graphics::PE_FINISH_ENABLE)) | flags;
        } else {
            self.pe.write(offset, size, value);
        }
    }

    fn token_line(&self) -> bool {
        self.pe_control & Graphics::PE_TOKEN != 0 && self.pe_control & Graphics::PE_TOKEN_ENABLE != 0
    }

    fn finish_line(&self) -> bool {
        self.pe_control & Graphics::PE_FINISH != 0 && self.pe_control & Graphics::PE_FINISH_ENABLE != 0
    }
}

/// Serial interface (GameCube controller ports): nothing is plugged in.
struct Si {
    regs: Regs<0x100>,
}

impl Si {
    const COMCSR: u32 = 0x34;
    const STATUS: u32 = 0x38;
    const TSTART: u32 = 1 << 0;
    const TCINT_MASK: u32 = 1 << 30;
    const TCINT: u32 = 1 << 31;

    fn write(&mut self, offset: u32, size: u32, value: u32) {
        if offset == Si::COMCSR && size == 4 {
            let old = self.regs.read(Si::COMCSR, 4);
            let mut next = (value & !Si::TCINT) | (old & Si::TCINT & !value);
            if value & Si::TSTART != 0 {
                // The transfer ends at once with "no response" from the selected port.
                let port = (value >> 1) & 3;
                let status = self.regs.read(Si::STATUS, 4) | 1 << (27 - 8 * port);
                self.regs.write(Si::STATUS, 4, status);
                next = (next & !Si::TSTART) | Si::TCINT;
            }
            self.regs.write(Si::COMCSR, 4, next);
        } else if offset == Si::STATUS && size == 4 {
            // Error bits are cleared by writing 1.
            let old = self.regs.read(Si::STATUS, 4);
            self.regs.write(Si::STATUS, 4, old & !value);
        } else {
            self.regs.write(offset, size, value);
        }
    }

    fn interrupt_line(&self) -> bool {
        let csr = self.regs.read(Si::COMCSR, 4);
        csr & Si::TCINT != 0 && csr & Si::TCINT_MASK != 0
    }
}

pub struct Bus {
    vi: Mutex<Vi>,
    exi: Mutex<Exi>,
    pub(crate) dsp: Mutex<Dsp>,
    ai: Mutex<Ai>,
    si: Mutex<Si>,
    pub graphics: Mutex<Graphics>,
    pub hollywood: Mutex<Hollywood>,
    /// Registers with no device behind them yet, by byte address.
    plain: Mutex<HashMap<u32, u8>>,
    logged: Mutex<HashSet<(u32, bool)>>,
    pub audio_sink: Mutex<Option<AudioSink>>,
}

/// Receives the audio interface's samples as each buffer starts: (left, right) pairs, the back
/// channels beside them (left, right) where the console's surround is played on rear speakers
/// (empty otherwise), and the rate they play at.
pub type AudioSink = Box<dyn FnMut(&[[i16; 2]], &[[i16; 2]], u32) + Send>;

impl Default for Bus {
    fn default() -> Self {
        Bus {
            vi: Mutex::new(Vi::new()),
            exi: Mutex::new(Exi::new()),
            dsp: Mutex::new(Dsp::new()),
            ai: Mutex::new(Ai { control: 0, regs: Regs([0; 0x20]), counting_since: None }),
            si: Mutex::new(Si { regs: Regs([0; 0x100]) }),
            graphics: Mutex::new(Graphics::new()),
            hollywood: Mutex::new(Hollywood { irq_flags: 0, irq_mask: 0, ipc: Ipc::default(), regs: Regs([0; 0x400]) }),
            plain: Mutex::default(),
            logged: Mutex::default(),
            audio_sink: Mutex::default(),
        }
    }
}

impl Machine {
    /// Called by the timer thread at the start of each video field.
    pub(crate) fn video_field(&self) {
        let mut vi = self.bus.vi.lock().unwrap();
        vi.begin_field();
        self.irq.set(cause::VI, vi.interrupt_line());
    }

    /// Called by the timer thread when the audio DMA has played out a buffer.
    pub(crate) fn audio_frame(&self, due: u64) {
        let mut dsp = self.bus.dsp.lock().unwrap();
        if dsp.audio_dma_enabled {
            self.start_audio_buffer(&mut dsp, due);
        }
    }

    /// The audio DMA starts a buffer at the guest time `at`: its samples go to the host, the
    /// game is interrupted to queue the next one, and the buffer's end is timed at the DSP's
    /// sample rate.
    fn start_audio_buffer(&self, dsp: &mut Dsp, at: u64) {
        let rate = self.bus.ai.lock().unwrap().dsp_sample_rate();
        let (address, blocks, queued) = dsp.start_audio_buffer(at, rate);
        self.irq.set(cause::DSP, dsp.interrupt_line());
        let frames = blocks * 8;
        let period = frames.max(8) as u64 * 1_000_000_000 / rate as u64;
        let next = at + period;
        let now = clock::now();
        self.timers.schedule(Event::AudioFrame, if next > now { next } else { now + period });
        if let Some(sink) = self.bus.audio_sink.lock().unwrap().as_mut() {
            // Big-endian stereo samples, right channel first.
            // (Silence for a buffer the game did not queue: see `Dsp::start_audio_buffer`.)
            let samples: Vec<[i16; 2]> = match self.mem.bytes(address, frames * 4).filter(|_| queued) {
                Some(bytes) => bytes
                    .chunks_exact(4)
                    .map(|s| [i16::from_be_bytes([s[2], s[3]]), i16::from_be_bytes([s[0], s[1]])])
                    .collect(),
                None => vec![[0; 2]; frames as usize],
            };
            let rear = dsp.rear_for(&samples);
            sink(&samples, rear.as_deref().unwrap_or(&[]), rate);
        }
    }

    fn dsp_read(&self, offset: u32, size: u32) -> u32 {
        let mut dsp = self.bus.dsp.lock().unwrap();
        let value = match size {
            4 => (dsp.read16(offset) as u32) << 16 | dsp.read16(offset + 2) as u32,
            _ => dsp.read16(offset & !1) as u32,
        };
        self.irq.set(cause::DSP, dsp.interrupt_line());
        value
    }

    fn dsp_write(&self, offset: u32, size: u32, value: u32) {
        let mut dsp = self.bus.dsp.lock().unwrap();
        let changed = match size {
            4 => dsp.write16(offset, (value >> 16) as u16, self.mem) | dsp.write16(offset + 2, value as u16, self.mem),
            _ => dsp.write16(offset & !1, value as u16, self.mem),
        };
        if changed {
            if dsp.audio_dma_enabled {
                self.start_audio_buffer(&mut dsp, clock::now());
            } else {
                self.timers.cancel(Event::AudioFrame);
            }
        }
        self.irq.set(cause::DSP, dsp.interrupt_line());
    }

    fn update_graphics_interrupts(&self, graphics: &Graphics) {
        self.irq.set(cause::PE_TOKEN, graphics.token_line());
        self.irq.set(cause::PE_FINISH, graphics.finish_line());
    }

    /// A write to the graphics command pipe.
    fn pipe_write(&self, size: u32, value: u32) {
        let mut graphics = self.bus.graphics.lock().unwrap();
        let bytes = value.to_be_bytes();
        let bytes = &bytes[4 - size as usize..];
        if !graphics.gp_linked() {
            // The game is building a display list: the pipe fills that buffer in memory and the
            // graphics processor runs it later, when the list is called. Byte by byte, so a
            // write that crosses the end of the buffer continues at its base.
            for &byte in bytes {
                let at = 0x8000_0000 | (graphics.fifo_write & 0x1FFF_FFFF);
                if sb4_runtime::Mem::is_ram(at, 1) {
                    self.mem.w8(at, byte);
                }
                graphics.advance_fifo(1);
            }
            return;
        }
        let mut markers = Vec::new();
        graphics.stream.write(bytes, self.mem, &mut markers);
        graphics.advance_fifo(size);
        if markers.is_empty() {
            return;
        }
        for marker in markers {
            match marker {
                Marker::DrawDone => graphics.pe_control |= Graphics::PE_FINISH,
                Marker::Token { value, interrupt } => {
                    graphics.token = value;
                    if interrupt {
                        graphics.pe_control |= Graphics::PE_TOKEN;
                    }
                }
            }
        }
        self.update_graphics_interrupts(&graphics);
    }

    fn pi_read(&self, offset: u32) -> Option<u32> {
        Some(match offset {
            0x00 => self.irq.cause(),
            0x04 => self.irq.mask(),
            0x24 => 0, // reset code: cold boot
            0x0C => self.bus.graphics.lock().unwrap().fifo_base,
            0x10 => self.bus.graphics.lock().unwrap().fifo_end,
            0x14 => self.bus.graphics.lock().unwrap().fifo_write_register(),
            0x2C => 0x2465_00B1, // chip revision
            _ => return None,
        })
    }

    fn pi_write(&self, offset: u32, value: u32) -> bool {
        match offset {
            // Cause bits are cleared at their devices; writes here only acknowledge.
            0x00 => true,
            0x04 => {
                self.irq.set_mask(value);
                true
            }
            0x0C => {
                self.bus.graphics.lock().unwrap().fifo_base = value;
                true
            }
            0x10 => {
                self.bus.graphics.lock().unwrap().fifo_end = value;
                true
            }
            0x14 => {
                self.bus.graphics.lock().unwrap().set_fifo_write_register(value);
                true
            }
            // Reset control and other writes with no effect here.
            0x18 | 0x24 => true,
            _ => false,
        }
    }

    fn hollywood_read(&self, offset: u32, size: u32) -> u32 {
        let hw = self.bus.hollywood.lock().unwrap();
        match offset {
            0x00 => hw.ipc.ppc_msg,
            0x04 => hw.ipc.ctrl(),
            0x08 => hw.ipc.arm_msg,
            // Free-running timer at 1/128 of the bus clock.
            0x10 => (clock::now() as u128 * 1_898_437 / 1_000_000_000) as u32,
            0x30 => hw.irq_flags,
            0x34 => hw.irq_mask,
            0x214 => 0x11, // chip version
            _ => hw.regs.read(offset, size),
        }
    }

    fn hollywood_write(&self, offset: u32, size: u32, value: u32) {
        let mut hw = self.bus.hollywood.lock().unwrap();
        match offset {
            0x00 => hw.ipc.ppc_msg = value,
            0x04 => {
                if hw.ipc.write_ctrl(value, self.mem) {
                    hw.irq_flags |= Hollywood::IRQ_IPC;
                }
            }
            0x30 => hw.irq_flags &= !value,
            0x34 => hw.irq_mask = value,
            _ => hw.regs.write(offset, size, value),
        }
        // Present the next acknowledgement or reply once the game has taken the last one.
        let pending = hw.irq_flags & Hollywood::IRQ_IPC != 0;
        if hw.ipc.pump(pending) {
            hw.irq_flags |= Hollywood::IRQ_IPC;
        }
        self.irq.set(cause::HOLLYWOOD, hw.interrupt_line());
    }

    fn plain_read(&self, addr: u32, size: u32) -> u32 {
        let plain = self.bus.plain.lock().unwrap();
        (0..size).fold(0, |acc, i| acc << 8 | *plain.get(&(addr + i)).unwrap_or(&0) as u32)
    }

    fn plain_write(&self, addr: u32, size: u32, value: u32) {
        let mut plain = self.bus.plain.lock().unwrap();
        for i in 0..size {
            plain.insert(addr + i, (value >> (8 * (size - 1 - i))) as u8);
        }
    }

    fn note_unmodelled(&self, addr: u32, size: u32, write: Option<u32>) {
        if self.bus.logged.lock().unwrap().insert((addr, write.is_some())) {
            match write {
                Some(value) => log_at!(1, "[bus] unmodelled register write{} {addr:08x} = {value:#x}", size * 8),
                None => log_at!(1, "[bus] unmodelled register read{} {addr:08x}", size * 8),
            }
        }
    }
}

/// Folds the register mirrors onto one address: physical, with the Hollywood alias bit cleared.
fn canonical(addr: u32) -> u32 {
    addr & 0x0F7F_FFFF
}

impl Hardware for Machine {
    fn read(&self, addr: u32, size: u32) -> u32 {
        let phys = canonical(addr);
        let value = match phys {
            // Frame buffer peeks (GXPeekARGB/GXPeekZ): the pixel's column in bits 2 to 11 and its
            // line in bits 12 to 21. The picture is drawn on the host GPU, which hands the pixel
            // back a few frames later (see `sb4_gx::peek`).
            0x0800_0000..=0x08FF_FFFF => {
                let mut graphics = self.bus.graphics.lock().unwrap();
                graphics.stream.peek(phys >> 2 & 0x3FF, phys >> 12 & 0x3FF, phys & 0x0040_0000 != 0)
            }
            0x0C00_0000..=0x0C00_007F => self.bus.graphics.lock().unwrap().cp_read(phys & 0x7F, size),
            0x0C00_1000..=0x0C00_10FF => self.bus.graphics.lock().unwrap().pe_read(phys & 0xFF, size),
            0x0C00_2000..=0x0C00_207F => self.bus.vi.lock().unwrap().read(phys & 0x7F, size),
            0x0C00_3000..=0x0C00_30FF => match self.pi_read(phys & 0xFF) {
                Some(value) => value,
                None => {
                    self.note_unmodelled(phys, size, None);
                    self.plain_read(phys, size)
                }
            },
            // Memory-protection registers: nothing depends on them.
            0x0C00_4000..=0x0C00_40FF => self.plain_read(phys, size),
            0x0C00_5000..=0x0C00_503F => self.dsp_read(phys & 0x3F, size),
            0x0C00_6400..=0x0C00_64FF | 0x0D00_6400..=0x0D00_64FF => {
                self.bus.si.lock().unwrap().regs.read(phys & 0xFF, size)
            }
            0x0C00_6800..=0x0C00_683F | 0x0D00_6800..=0x0D00_683F => {
                self.bus.exi.lock().unwrap().read(phys & 0x3F)
            }
            0x0C00_6C00..=0x0C00_6C1F | 0x0D00_6C00..=0x0D00_6C1F => {
                let ai = self.bus.ai.lock().unwrap();
                match phys & 0x1F {
                    0x00 => ai.control,
                    0x08 => ai.sample_count(),
                    offset => ai.regs.read(offset, size),
                }
            }
            0x0D00_0000..=0x0D00_03FF => self.hollywood_read(phys & 0x3FF, size),
            // Disc interface configuration: reads 1 on a retail console.
            0x0C00_6024 | 0x0D00_6024 => 1,
            _ => {
                self.note_unmodelled(phys, size, None);
                self.plain_read(phys, size)
            }
        };
        log_at!(3, "[bus] read{} {phys:08x} -> {value:#x}", size * 8);
        value
    }

    fn write(&self, addr: u32, size: u32, value: u32) {
        let phys = canonical(addr);
        log_at!(3, "[bus] write{} {phys:08x} = {value:#x}", size * 8);
        match phys {
            // Frame buffer pokes: the picture is drawn on the host GPU only.
            0x0800_0000..=0x08FF_FFFF => {}
            // The whole 32-byte pipe block gathers writes, whatever the offset: a paired store
            // lands its second value four bytes in.
            0x0C00_8000..=0x0C00_801F => self.pipe_write(size, value),
            0x0C00_0000..=0x0C00_007F => self.bus.graphics.lock().unwrap().cp.write(phys & 0x7F, size, value),
            0x0C00_1000..=0x0C00_10FF => {
                let mut graphics = self.bus.graphics.lock().unwrap();
                graphics.pe_write(phys & 0xFF, size, value);
                self.update_graphics_interrupts(&graphics);
            }
            0x0C00_2000..=0x0C00_207F => {
                let mut vi = self.bus.vi.lock().unwrap();
                vi.write(phys & 0x7F, size, value);
                self.irq.set(cause::VI, vi.interrupt_line());
            }
            0x0C00_3000..=0x0C00_30FF => {
                if !self.pi_write(phys & 0xFF, value) {
                    self.note_unmodelled(phys, size, Some(value));
                    self.plain_write(phys, size, value);
                }
            }
            0x0C00_4000..=0x0C00_40FF => self.plain_write(phys, size, value),
            0x0C00_5000..=0x0C00_503F => self.dsp_write(phys & 0x3F, size, value),
            0x0C00_6400..=0x0C00_64FF | 0x0D00_6400..=0x0D00_64FF => {
                let mut si = self.bus.si.lock().unwrap();
                si.write(phys & 0xFF, size, value);
                self.irq.set(cause::SI, si.interrupt_line());
            }
            0x0C00_6800..=0x0C00_683F | 0x0D00_6800..=0x0D00_683F => {
                let mut exi = self.bus.exi.lock().unwrap();
                exi.write(phys & 0x3F, value, self.mem);
                self.irq.set(cause::EXI, exi.interrupt_line());
            }
            0x0C00_6C00..=0x0C00_6C1F | 0x0D00_6C00..=0x0D00_6C1F => {
                let mut ai = self.bus.ai.lock().unwrap();
                match phys & 0x1F {
                    0x00 => ai.write_control(value),
                    offset => ai.regs.write(offset, size, value),
                }
                self.irq.set(cause::AI, ai.interrupt_line());
            }
            0x0D00_0000..=0x0D00_03FF => self.hollywood_write(phys & 0x3FF, size, value),
            _ => {
                self.note_unmodelled(phys, size, Some(value));
                self.plain_write(phys, size, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Graphics;

    /// A 256-byte FIFO as GX sets it: the end register holds the last word.
    fn fifo() -> Graphics {
        let mut g = Graphics::new();
        g.fifo_base = 0x0010_0000;
        g.fifo_end = 0x0010_0000 + 0x100 - 4;
        g.set_fifo_write_register(0x0010_0000);
        g
    }

    #[test]
    fn fifo_wraps_after_its_last_byte() {
        let mut g = fifo();
        // Byte writes into the last word stay in the buffer.
        g.set_fifo_write_register(0x0010_00FC);
        for expected in [0x0010_00FD, 0x0010_00FE, 0x0010_00FF] {
            g.advance_fifo(1);
            assert_eq!(g.fifo_write_register(), expected);
        }
        // The byte after the buffer is its base, and the wrap shows in bit 29.
        g.advance_fifo(1);
        assert_eq!(g.fifo_write_register(), 0x0010_0000 | Graphics::FIFO_WRAPPED);
        // Further writes keep the flag; setting the pointer clears it.
        g.advance_fifo(4);
        assert_eq!(g.fifo_write_register(), 0x0010_0004 | Graphics::FIFO_WRAPPED);
        g.set_fifo_write_register(0x0010_0040 | Graphics::FIFO_WRAPPED);
        assert_eq!(g.fifo_write_register(), 0x0010_0040);
    }

    #[test]
    fn a_write_across_the_end_continues_at_the_base() {
        let mut g = fifo();
        g.set_fifo_write_register(0x0010_00FE);
        g.advance_fifo(4);
        assert_eq!(g.fifo_write_register(), 0x0010_0002 | Graphics::FIFO_WRAPPED);
        // Word writes from the base come back to it after a full lap.
        g.set_fifo_write_register(0x0010_0000);
        for _ in 0..0x40 {
            g.advance_fifo(4);
        }
        assert_eq!(g.fifo_write_register(), 0x0010_0000 | Graphics::FIFO_WRAPPED);
    }

    #[test]
    fn no_fifo_no_wrap() {
        let mut g = Graphics::new();
        g.advance_fifo(4);
        assert_eq!(g.fifo_write_register(), 4);
    }
}
