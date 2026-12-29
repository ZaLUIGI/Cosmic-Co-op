//! The audio DSP's host-side registers: two mailboxes, a control register, the auxiliary-RAM
//! DMA, and the audio DMA that feeds the audio interface.
//!
//! The DSP itself is modelled at the level of the programs the game loads into it: the boot
//! ROM, the OS's startup stub, and the game's audio program, which runs in [`sb4_audio::dac`].

use crate::log_at;
use sb4_audio::dac::{self, Dac, Mail, Next, RearMatch, Surround};
use sb4_runtime::Mem;
use std::collections::VecDeque;
use sb4_runtime::clock;

const CSR_RESET: u16 = 1 << 0;
const CSR_HALT: u16 = 1 << 2;
const CSR_AID_INT: u16 = 1 << 3;
const CSR_AID_MASK: u16 = 1 << 4;
const CSR_ARAM_INT: u16 = 1 << 5;
const CSR_ARAM_MASK: u16 = 1 << 6;
const CSR_DSP_INT: u16 = 1 << 7;
const CSR_DSP_MASK: u16 = 1 << 8;
const CSR_INIT: u16 = 1 << 11;
const CSR_INTS: u16 = CSR_AID_INT | CSR_ARAM_INT | CSR_DSP_INT;

const ARAM_SIZE: usize = 16 << 20;

/// The program the DSP is running.
enum Program {
    /// Boot ROM: announces itself, then accepts a program upload.
    Rom,
    /// The OS's startup stub: sends one mail and stops.
    InitStub,
    /// The game's audio program.
    Dac(Box<Dac>),
}

impl Program {
    fn name(&self) -> &'static str {
        match self {
            Program::Rom => "boot ROM",
            Program::InitStub => "startup stub",
            Program::Dac(_) => "audio program",
        }
    }
}

/// A program upload in progress: the boot ROM takes (command, value) mail pairs.
#[derive(Default)]
struct Upload {
    command: Option<u32>,
    source: u32,
    length: u32,
}

/// The buffer the audio DMA is playing.
#[derive(Clone, Copy)]
struct AudioBuffer {
    /// The guest time it started at.
    started: u64,
    /// Length in 32-byte blocks (8 stereo samples each).
    blocks: u32,
    rate: u32,
}

pub struct Dsp {
    control: u16,
    program: Program,
    /// Mail from the DSP to the CPU, and whether reading it raises the DSP interrupt.
    outbox: VecDeque<Mail>,
    last_mail: u32,
    upload: Upload,
    inbox_high: u16,
    regs: [u16; 0x20],
    aram: Vec<u8>,
    pub audio_dma_enabled: bool,
    audio_buffer: Option<AudioBuffer>,
    /// The last audio DMA setup logged: blocks and rate.
    logged_dma: (u32, u32),
    /// The game has set the audio DMA up (written its address or length) since a buffer last
    /// started; and how many buffers in a row have started without, each one played before.
    queued: bool,
    missed: u32,
    /// What the program makes of the back buffers (see [`Surround`]), and with
    /// [`Surround::Rear`], its back channels waiting for the audio interface.
    surround: Surround,
    rear: RearMatch,
    /// The loudest back sample played since the back channels were last said in the log.
    rear_loudest: i32,
}

impl Dsp {
    pub fn new() -> Self {
        Dsp {
            control: CSR_HALT,
            program: Program::Rom,
            outbox: VecDeque::new(),
            last_mail: 0,
            upload: Upload::default(),
            inbox_high: 0,
            regs: [0; 0x20],
            aram: Vec::new(),
            audio_dma_enabled: false,
            audio_buffer: None,
            logged_dma: (0, 0),
            queued: false,
            missed: 0,
            surround: Surround::Off,
            rear: RearMatch::default(),
            rear_loudest: 0,
        }
    }

    /// What the audio program is to make of the back buffers, from its next start.
    pub fn set_surround(&mut self, surround: Surround) {
        self.surround = surround;
    }

    /// With [`Surround::Rear`]: the back channels (left, right) to play with `played`, a buffer
    /// of the front ones the audio DMA starts. `None` otherwise.
    pub fn rear_for(&mut self, played: &[[i16; 2]]) -> Option<Vec<[i16; 2]>> {
        if self.surround != Surround::Rear {
            return None;
        }
        let rear = self.rear.take(played);
        let loudest = rear.iter().flatten().map(|&v| (v as i32).abs()).max().unwrap_or(0);
        self.rear_loudest = self.rear_loudest.max(loudest);
        let (found, missed) = (self.rear.found, self.rear.missed);
        // Now and then, how well the back channels follow the front, and how loud they were.
        if (found + missed).is_power_of_two() || (found + missed) % 4096 == 0 {
            log_at!(
                1,
                "[dsp] back channels: {found} buffers played with theirs, {missed} found nowhere, {} samples never played; loudest since: {}",
                self.rear.skipped,
                std::mem::take(&mut self.rear_loudest)
            );
        }
        Some(rear)
    }

    pub fn interrupt_line(&self) -> bool {
        let c = self.control;
        (c & CSR_AID_INT != 0 && c & CSR_AID_MASK != 0)
            || (c & CSR_ARAM_INT != 0 && c & CSR_ARAM_MASK != 0)
            || (c & CSR_DSP_INT != 0 && c & CSR_DSP_MASK != 0)
    }

    /// Queues mail for the CPU, as Dolphin models the mailbox: an interrupting mail interrupts
    /// at once if nothing is waiting, and otherwise when the CPU reads the mail at the front.
    fn push_mail(&mut self, (mail, interrupt): Mail) {
        if interrupt {
            match self.outbox.front_mut() {
                None => self.control |= CSR_DSP_INT,
                Some(front) => front.1 = true,
            }
        }
        self.outbox.push_back((mail, false));
    }

    fn start(&mut self, program: Program) {
        log_at!(2, "[dsp] starting the {}", program.name());
        self.program = program;
        self.outbox.clear();
        let mut out = Vec::new();
        match &mut self.program {
            Program::Rom => {
                self.upload = Upload::default();
                out.push((0x8071_FEED, false));
            }
            Program::InitStub => out.push((0x8054_4348, false)),
            Program::Dac(dac) => dac.start(&mut out),
        }
        out.into_iter().for_each(|mail| self.push_mail(mail));
    }

    /// Starts the program the game handed over: `length` bytes of code at `address`.
    fn load_program(&mut self, address: u32, length: u32, mem: Mem) {
        let hash = mem.bytes(address, length).map_or(0, dac::program_hash);
        match dac::identify(hash) {
            Some(games) => log_at!(1, "[dsp] audio program {hash:08x} ({games}), {length} bytes from {address:08x}"),
            None => log_at!(
                1,
                "[dsp] unknown DSP program {hash:08x} ({length} bytes from {address:08x}); running it as the audio program"
            ),
        }
        let mut dac = Box::<Dac>::default();
        dac.set_surround(self.surround);
        self.rear = RearMatch::default();
        self.start(Program::Dac(dac));
    }

    fn write_control(&mut self, value: u16) {
        let mut next = (self.control & CSR_INTS) | (value & !(CSR_INTS | CSR_RESET));
        // Interrupt flags are cleared by writing 1.
        next &= !(value & CSR_INTS);
        let was_init = self.control & CSR_INIT != 0;
        self.control = next;
        if value & CSR_RESET != 0 {
            self.start(Program::Rom);
        } else if was_init && value & CSR_INIT == 0 {
            self.start(Program::InitStub);
        }
    }

    fn mail_from_cpu(&mut self, mail: u32, mem: Mem) {
        log_at!(3, "[dsp] mail from game {mail:08x} ({})", self.program.name());
        match &mut self.program {
            Program::Rom => match self.upload.command.take() {
                None => self.upload.command = Some(mail),
                Some(0x80F3_A001) => self.upload.source = mail,
                Some(0x80F3_A002) => self.upload.length = mail,
                // Entry vector: the upload is complete and the program starts.
                Some(0x80F3_D001) => self.load_program(self.upload.source, self.upload.length & 0xFFFF, mem),
                Some(_) => {}
            },
            Program::InitStub => {}
            Program::Dac(dac) => {
                let mut out = Vec::new();
                let next = dac.handle_mail(mail, mem, &mut out);
                for note in dac.take_notices() {
                    log_at!(1, "[dsp] {note}");
                }
                if self.surround == Surround::Rear {
                    self.rear.add(dac.take_rear());
                }
                out.into_iter().for_each(|mail| self.push_mail(mail));
                match next {
                    Next::Stay => {}
                    Next::Reset => self.start(Program::Rom),
                    Next::Switch { address, length } => self.load_program(address, length, mem),
                }
            }
        }
    }

    /// The audio DMA moves on to the buffer in its start-address and length registers (at the
    /// guest time `started`, playing at `rate` samples a second) and raises its interrupt so
    /// the game can queue the next one. Returns the buffer's address and length in 32-byte
    /// blocks, and whether the game queued it: a console plays the last buffer again where the
    /// game was too late to say the next, but the game here is late only where the port held
    /// it up (waiting for the renderer, or for a disc read), for many buffers at once, and what
    /// was heard was a stutter of a few notes again and again.
    pub fn start_audio_buffer(&mut self, started: u64, rate: u32) -> (u32, u32, bool) {
        let address = ((self.regs[0x30 / 2] as u32) << 16 | self.regs[0x32 / 2] as u32) & !0x1F;
        let blocks = self.regs[0x36 / 2] as u32 & 0x7FFF;
        if (blocks, rate) != self.logged_dma {
            self.logged_dma = (blocks, rate);
            log_at!(1, "[dsp] audio DMA: buffers of {} samples at {rate} Hz", blocks * 8);
        }
        self.audio_buffer = Some(AudioBuffer { started, blocks, rate });
        self.control |= CSR_AID_INT;
        let queued = std::mem::replace(&mut self.queued, false);
        if !queued {
            self.missed += 1;
        } else if self.missed > 0 {
            let ms = u64::from(self.missed) * u64::from(blocks) * 8 * 1000 / u64::from(rate.max(1));
            eprintln!("[audio] the game queued no sound for {} buffers in a row ({ms} ms): silence in their place", self.missed);
            self.missed = 0;
        }
        (address, blocks, queued)
    }

    /// Blocks left in the playing buffer, counting from zero as the hardware does.
    fn audio_blocks_left(&self) -> u16 {
        let Some(buffer) = self.audio_buffer.filter(|_| self.audio_dma_enabled) else { return 0 };
        let played = (clock::now().saturating_sub(buffer.started) as u128 * buffer.rate as u128 / 1_000_000_000 / 8) as u64;
        (buffer.blocks as u64).saturating_sub(1).saturating_sub(played) as u16
    }

    fn aram_dma(&mut self, mem: Mem) {
        let word = |regs: &[u16; 0x20], offset: usize| (regs[offset / 2] as u32) << 16 | regs[offset / 2 + 1] as u32;
        let main = word(&self.regs, 0x20);
        let aram = word(&self.regs, 0x24) as usize;
        let count = word(&self.regs, 0x28);
        let to_main = count & 0x8000_0000 != 0;
        let len = (count & 0x7FFF_FFFF) as usize;
        if self.aram.is_empty() {
            self.aram = vec![0; ARAM_SIZE];
        }
        if aram + len <= ARAM_SIZE && sb4_runtime::Mem::is_ram(main, len as u32) {
            if to_main {
                mem.write_bytes(main, &self.aram[aram..aram + len]);
            } else {
                self.aram[aram..aram + len].copy_from_slice(&mem.read_bytes(main, len as u32));
            }
        }
        self.control |= CSR_ARAM_INT;
    }

    pub fn read16(&mut self, offset: u32) -> u16 {
        match offset {
            // CPU-to-DSP mailbox: the DSP takes mail at once, so "busy" is never set.
            0x00 | 0x02 => 0,
            // DSP-to-CPU mailbox. The top bit of the high half says a mail is waiting; reading
            // the low half takes the mail.
            0x04 => {
                if let Some(&(mail, _)) = self.outbox.front() {
                    self.last_mail = mail;
                }
                (self.last_mail >> 16) as u16
            }
            0x06 => {
                if let Some((mail, interrupt)) = self.outbox.pop_front() {
                    self.last_mail = mail;
                    if interrupt {
                        self.control |= CSR_DSP_INT;
                    }
                }
                self.last_mail &= !0x8000_0000;
                self.last_mail as u16
            }
            0x0A => self.control,
            0x3A => self.audio_blocks_left(),
            _ => self.regs.get((offset / 2) as usize).copied().unwrap_or(0),
        }
    }

    /// Returns true if the write turned the audio DMA on or off.
    pub fn write16(&mut self, offset: u32, value: u16, mem: Mem) -> bool {
        match offset {
            0x00 => self.inbox_high = value,
            0x02 => self.mail_from_cpu((self.inbox_high as u32) << 16 | value as u32, mem),
            0x0A => self.write_control(value),
            _ => {
                if let Some(reg) = self.regs.get_mut((offset / 2) as usize) {
                    *reg = value;
                }
                if matches!(offset, 0x30 | 0x32 | 0x36) {
                    self.queued = true;
                }
                match offset {
                    0x2A => self.aram_dma(mem),
                    0x36 => {
                        let enabled = value & 0x8000 != 0;
                        let changed = enabled != self.audio_dma_enabled;
                        self.audio_dma_enabled = enabled;
                        if !enabled {
                            self.audio_buffer = None;
                        }
                        return changed;
                    }
                    _ => {}
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(dsp: &mut Dsp, mem: Mem, mail: u32) {
        dsp.write16(0x00, (mail >> 16) as u16, mem);
        dsp.write16(0x02, mail as u16, mem);
        assert_eq!(dsp.read16(0x00) & 0x8000, 0, "mail is taken at once");
    }

    fn receive(dsp: &mut Dsp) -> Option<u32> {
        let high = dsp.read16(0x04);
        (high & 0x8000 != 0).then(|| (high as u32) << 16 | dsp.read16(0x06) as u32)
    }

    fn take_dsp_interrupt(dsp: &mut Dsp, mem: Mem) -> bool {
        let raised = dsp.read16(0x0A) & CSR_DSP_INT != 0;
        dsp.write16(0x0A, dsp.control & !CSR_INTS | CSR_DSP_INT, mem);
        raised
    }

    /// Resets the DSP and uploads `code` through the boot ROM.
    fn boot(mem: Mem, code: &[u8]) -> Dsp {
        let mut dsp = Dsp::new();
        dsp.write16(0x0A, 0x08AD, mem);
        assert_eq!(receive(&mut dsp), Some(0x8071_FEED));
        mem.write_bytes(0x8012_3400, code);
        let length = code.len() as u32;
        for mail in [0x80F3_A001, 0x8012_3400, 0x80F3_C002, 0, 0x80F3_A002, length, 0x80F3_B002, 0, 0x80F3_D001, 0x10] {
            send(&mut dsp, mem, mail);
        }
        dsp
    }

    #[test]
    fn os_startup_handshake() {
        let mem = Mem::new();
        let mut dsp = Dsp::new();
        // Reset: the boot ROM announces itself and the reset bit reads back clear.
        dsp.write16(0x0A, 0x08AC, mem);
        dsp.write16(0x0A, 0x08AD, mem);
        assert_eq!(dsp.read16(0x0A) & CSR_RESET, 0);
        assert_eq!(dsp.read16(0x04), 0x8071);
        assert_eq!(dsp.read16(0x06), 0xFEED);
        assert_eq!(dsp.read16(0x04), 0x0071, "the last mail stays, marked as read");

        // Auxiliary-RAM DMA completes at once and flags its interrupt.
        mem.write_bytes(0x8100_0000, &[1, 2, 3, 4]);
        dsp.write16(0x20, 0x0100, mem);
        dsp.write16(0x22, 0x0000, mem);
        dsp.write16(0x24, 0, mem);
        dsp.write16(0x26, 0, mem);
        dsp.write16(0x28, 0, mem);
        dsp.write16(0x2A, 4, mem);
        assert!(dsp.read16(0x0A) & CSR_ARAM_INT != 0);
        dsp.write16(0x0A, dsp.control, mem);
        assert_eq!(dsp.read16(0x0A) & CSR_ARAM_INT, 0, "acknowledged by writing it back");

        // Dropping the init bit starts the startup stub, which sends its one mail.
        let control = dsp.read16(0x0A);
        dsp.write16(0x0A, control & !CSR_INIT, mem);
        assert_eq!(receive(&mut dsp), Some(0x8054_4348));
    }

    #[test]
    fn the_audio_program_starts_after_its_upload() {
        let mem = Mem::new();
        let mut dsp = boot(mem, &[0x12; 0x40]);
        assert!(matches!(dsp.program, Program::Dac(_)));
        assert_eq!((dsp.upload.source, dsp.upload.length), (0x8012_3400, 0x40));
        // "Initialized" raises the DSP interrupt; the handshake word follows.
        assert!(take_dsp_interrupt(&mut dsp, mem));
        assert_eq!(receive(&mut dsp), Some(0xDCD1_0000));
        assert_eq!(receive(&mut dsp), Some(0xF355_1111));
        assert_eq!(receive(&mut dsp), None);

        // A two-mail command (here: where audio RAM starts) is acknowledged with a sync mail
        // carrying its sync word.
        for mail in [2, 0x8E12_0000, 0x9000_0800] {
            send(&mut dsp, mem, mail);
        }
        assert!(take_dsp_interrupt(&mut dsp, mem));
        assert_eq!(receive(&mut dsp), Some(0xDCD1_0004));
        assert_eq!(receive(&mut dsp), Some(0xF355_8E12));
        assert_eq!(receive(&mut dsp), None);
    }

    #[test]
    fn a_queued_interrupting_mail_interrupts_when_the_mail_ahead_is_read() {
        let mem = Mem::new();
        let mut dsp = boot(mem, &[0; 0x20]);
        while receive(&mut dsp).is_some() {}
        take_dsp_interrupt(&mut dsp, mem);
        // Two one-mail commands, both unread: only the first interrupts at once.
        send(&mut dsp, mem, 1);
        send(&mut dsp, mem, 0x8000_0000);
        assert!(take_dsp_interrupt(&mut dsp, mem));
        send(&mut dsp, mem, 1);
        send(&mut dsp, mem, 0x8300_0000);
        assert!(!take_dsp_interrupt(&mut dsp, mem));
        assert_eq!(receive(&mut dsp), Some(0xDCD1_0004));
        assert!(take_dsp_interrupt(&mut dsp, mem), "reading the front mail raises the queued interrupt");
        let rest: Vec<u32> = std::iter::from_fn(|| receive(&mut dsp)).collect();
        assert_eq!(rest, [0xF355_8000, 0xDCD1_0004, 0xF355_8300]);
        assert!(!take_dsp_interrupt(&mut dsp, mem));
    }

    #[test]
    fn audio_dma_buffers_come_from_the_start_and_length_registers() {
        let mem = Mem::new();
        let mut dsp = Dsp::new();
        dsp.write16(0x30, 0x008B, mem);
        dsp.write16(0x32, 0x4FE0, mem);
        assert!(dsp.write16(0x36, 0x8000 | 70, mem), "enabling is reported");
        assert!(!dsp.write16(0x36, 0x8000 | 70, mem), "staying enabled is not");
        let now = clock::now();
        assert_eq!(dsp.start_audio_buffer(now, 32_000), (0x008B_4FE0, 70, true));
        assert!(dsp.read16(0x0A) & CSR_AID_INT != 0, "the game is told it can queue the next buffer");
        let left = u128::from(dsp.read16(0x3A));
        // As many blocks of eight frames as have been played since, on a PC that may be busy.
        let played = u128::from(clock::now() - now) * 32_000 / 8 / 1_000_000_000;
        assert!(left <= 69 && left + played + 1 >= 69, "{left} left after {played} played");
        // Once the buffer has played out the count stays at zero until the next one starts.
        // (Guest time starts at zero: the buffer is put 30 ms back by waiting for them.)
        std::thread::sleep(std::time::Duration::from_millis(30));
        dsp.audio_buffer = Some(AudioBuffer { started: now, blocks: 70, rate: 32_000 });
        assert_eq!(dsp.read16(0x3A), 0);
        assert!(dsp.write16(0x36, 70, mem), "disabling is reported");
        assert_eq!(dsp.read16(0x3A), 0);
    }

    #[test]
    fn a_buffer_the_game_did_not_queue_is_told_apart() {
        let mem = Mem::new();
        let mut dsp = Dsp::new();
        dsp.write16(0x30, 0x008B, mem);
        dsp.write16(0x32, 0x4FE0, mem);
        dsp.write16(0x36, 0x8000 | 70, mem);
        let now = clock::now();
        assert!(dsp.start_audio_buffer(now, 32_000).2, "the first is queued");
        // The game was held up: the same buffer comes round again, twice.
        assert!(!dsp.start_audio_buffer(now, 32_000).2);
        assert!(!dsp.start_audio_buffer(now, 32_000).2);
        assert_eq!(dsp.missed, 2);
        // Its next is queued again, by its address alone or by its length alone.
        dsp.write16(0x32, 0x5000, mem);
        assert_eq!(dsp.start_audio_buffer(now, 32_000), (0x008B_5000, 70, true));
        assert_eq!(dsp.missed, 0);
        dsp.write16(0x36, 0x8000 | 70, mem);
        assert!(dsp.start_audio_buffer(now, 32_000).2);
    }
}
