//! The "DAC" audio program of Nintendo's Zelda family, in the version the game uploads
//! (Wii: samples come from main memory, positional volumes doubled, the render command carries
//! two extra words).
//!
//! The game talks to it through the DSP mailboxes:
//!
//! - A command is a mail with its length in mails, then the command word and its parameters.
//!   Each command is acknowledged with an interrupting "sync" mail and `F355xxxx`, `xxxx` being
//!   the command word's top half.
//! - Command 02 renders a number of 0x50-sample frames. Within a frame the program mixes voices
//!   16 at a time, each group only once the game has sent a zero mail and then a mail giving
//!   the group number and a bit per voice to mix. After each frame it acknowledges with
//!   `F355FFnn`; after the last it sends "frame end" and runs no more commands until the game
//!   answers with "continue".

mod decode;
mod prologic;
mod rear;
mod renderer;
mod vpb;

pub use decode::{decode_afc, pcm8, pcm16};
use renderer::Renderer;
pub use rear::RearMatch;
pub use renderer::{FRAME, Notice, RearSample, Surround};
use sb4_runtime::Mem;

/// Mails from the program to the game.
pub const DSP_INIT: u32 = 0xDCD1_0000;
pub const DSP_SYNC: u32 = 0xDCD1_0004;
pub const DSP_FRAME_END: u32 = 0xDCD1_0005;
/// Mails from the game, after "frame end".
pub const MAIL_RESUME: u32 = 0xCDD1_0000;
pub const MAIL_NEW_UCODE: u32 = 0xCDD1_0001;
pub const MAIL_RESET: u32 = 0xCDD1_0002;
pub const MAIL_CONTINUE: u32 = 0xCDD1_0003;

/// The program's identity: Dolphin's hash of the uploaded code ("HashEctor").
pub fn program_hash(code: &[u8]) -> u32 {
    code.iter().fold(0u32, |crc, &b| (crc ^ b as u32).rotate_left(3))
}

/// Versions of this program that behave like the one implemented here, by hash.
const KNOWN_VERSIONS: [(u32, &str); 4] = [
    (0x6C3F6F94, "Twilight Princess (Wii)"),
    (0xD643001F, "Super Mario Galaxy 1 and 2"),
    (0xB7EB9A9C, "Pikmin (New Play Control)"),
    (0xEAEB38CC, "Pikmin 2 (New Play Control)"),
];

/// The games a program hash belongs to, if it is a version of this program.
pub fn identify(hash: u32) -> Option<&'static str> {
    KNOWN_VERSIONS.iter().find(|(h, _)| *h == hash).map(|(_, name)| *name)
}

/// A mail for the game, and whether it raises the DSP interrupt.
pub type Mail = (u32, bool);

/// What the DSP should do after a mail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Stay,
    /// Back to the boot ROM.
    Reset,
    /// The game handed over another program: code at `address`, `length` bytes.
    Switch { address: u32, length: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Waiting,
    /// A zero mail arrived during rendering: the next mail is a voice-group mail.
    Rendering,
    WritingCommand,
    Halted,
}

pub struct Dac {
    state: State,
    expected_mails: u32,
    /// Voices below this may be mixed in the current frame.
    sync_max_voice: u32,
    /// One bit per voice (bit 15 = first of the group): mix it this frame.
    voice_flags: [u16; 256],
    commands: [u32; 64],
    read: usize,
    write: usize,
    pending: u32,
    can_execute: bool,
    frames_requested: u32,
    voices_per_frame: u16,
    frame: u32,
    voice: u32,
    /// Mails describing a program the game is switching to.
    upload: Option<Vec<u32>>,
    renderer: Renderer,
    /// Halts and other events worth logging, taken by [`Dac::take_notices`].
    notes: Vec<String>,
    reported: Vec<Notice>,
}

impl Default for Dac {
    fn default() -> Self {
        Dac {
            state: State::Waiting,
            expected_mails: 0,
            sync_max_voice: 0,
            voice_flags: [0; 256],
            commands: [0; 64],
            read: 0,
            write: 0,
            pending: 0,
            can_execute: true,
            frames_requested: 0,
            voices_per_frame: 0,
            frame: 0,
            voice: 0,
            upload: None,
            renderer: Renderer::default(),
            notes: Vec::new(),
            reported: Vec::new(),
        }
    }
}

impl Dac {
    /// The program's first mails: "initialized" and a handshake word.
    pub fn start(&mut self, out: &mut Vec<Mail>) {
        out.push((DSP_INIT, true));
        out.push((0xF355_1111, false));
    }

    /// What becomes of the back buffers the game mixes into with the console set to surround.
    pub fn set_surround(&mut self, surround: Surround) {
        self.renderer.set_surround(surround);
    }

    /// With [`Surround::Rear`]: the samples rendered since the last call (front left and right as
    /// written to the outputs, back left and right), oldest first.
    pub fn take_rear(&mut self) -> Vec<RearSample> {
        self.renderer.take_rear()
    }

    /// Notable events since the last call, each worded for a log line.
    pub fn take_notices(&mut self) -> Vec<String> {
        for notice in std::mem::take(&mut self.renderer.notices) {
            if !self.reported.contains(&notice) {
                self.reported.push(notice);
                self.notes.push(match notice {
                    Notice::UnknownSource(s) => format!("voice sample source {s:#x} is not implemented; the voice is silent"),
                    Notice::UnknownBuffer(id) => format!("voice mix to unknown buffer {id:#06x} dropped"),
                    Notice::UnknownReverbDestination(id) => format!("reverb return to unknown buffer {id:#06x} dropped"),
                });
            }
        }
        std::mem::take(&mut self.notes)
    }

    pub fn halted(&self) -> bool {
        self.state == State::Halted
    }

    fn halt(&mut self, why: String) {
        self.notes.push(format!("program halted: {why}"));
        self.state = State::Halted;
    }

    fn rendering(&self) -> bool {
        self.frame != self.frames_requested
    }

    fn read32(&mut self) -> u32 {
        if self.read == self.write {
            self.notes.push("command read past its parameters".into());
            return 0;
        }
        let value = self.commands[self.read];
        self.read = (self.read + 1) % self.commands.len();
        value
    }

    fn write32(&mut self, value: u32) {
        self.commands[self.write] = value;
        self.write = (self.write + 1) % self.commands.len();
    }

    fn ack(out: &mut Vec<Mail>, sync: u16) {
        out.push((DSP_SYNC, true));
        out.push((0xF355_0000 | sync as u32, false));
    }

    /// Handles one mail from the game; replies go to `out`.
    pub fn handle_mail(&mut self, mail: u32, mem: Mem, out: &mut Vec<Mail>) -> Next {
        if let Some(upload) = self.upload.as_mut() {
            upload.push(mail);
            if upload.len() < 10 {
                return Next::Stay;
            }
            // Program-switch parameters: the code's address and length are the fourth and fifth.
            let (address, length) = (upload[3], upload[4] & 0xFFFF);
            self.upload = None;
            return Next::Switch { address, length };
        }
        match self.state {
            State::Waiting => {
                if mail & 0x8000_0000 != 0 {
                    // The program does not check the CDD1 prefix.
                    match 0xCDD1_0000 | (mail & 0xFFFF) {
                        MAIL_NEW_UCODE => {
                            self.can_execute = true;
                            self.run_pending(mem, out);
                            // Collects the new program's description even if a command halted.
                            self.state = State::Waiting;
                            self.upload = Some(Vec::new());
                        }
                        MAIL_RESET => {
                            self.state = State::Halted;
                            return Next::Reset;
                        }
                        MAIL_CONTINUE => {
                            self.can_execute = true;
                            self.run_pending(mem, out);
                        }
                        other => self.halt(format!("end-of-frame mail {other:08x}")),
                    }
                } else if mail & 0xFFFF == 0 {
                    if self.rendering() {
                        self.state = State::Rendering;
                    } else {
                        self.halt(format!("voice sync mail {mail:08x} while not rendering"));
                    }
                } else {
                    self.state = State::WritingCommand;
                    self.expected_mails = mail & 0xFFFF;
                }
            }
            State::Rendering => {
                let group = (mail >> 16) & 0xFF;
                self.sync_max_voice = (((mail >> 16) & 0xF) + 1) << 4;
                self.voice_flags[group as usize] = mail as u16;
                self.render(mem, out);
                self.state = State::Waiting;
            }
            State::WritingCommand => {
                self.write32(mail);
                self.expected_mails -= 1;
                if self.expected_mails == 0 {
                    self.pending += 1;
                    self.state = State::Waiting;
                    self.run_pending(mem, out);
                }
            }
            State::Halted => {}
        }
        Next::Stay
    }

    fn run_pending(&mut self, mem: Mem, out: &mut Vec<Mail>) {
        if self.rendering() || !self.can_execute {
            return;
        }
        while self.pending > 0 {
            if self.read == self.write {
                self.pending = 0;
                break;
            }
            let word = self.read32();
            if word & 0x8000_0000 == 0 {
                continue;
            }
            let command = (word >> 24) & 0x7F;
            let sync = (word >> 16) as u16;
            let extra = word as u16;
            self.pending -= 1;
            match command {
                0x00 | 0x03 | 0x0A | 0x0B | 0x0C | 0x0F => Self::ack(out, sync),
                // Setup: voice blocks, mixing tables, ADPCM coefficients, reverb blocks.
                0x01 => {
                    self.voices_per_frame = extra;
                    let vpbs = self.read32();
                    self.renderer.set_vpb_base(vpbs);
                    let tables = self.read32();
                    let afc = self.read32();
                    self.renderer.load_tables(mem, tables, afc);
                    let reverb = self.read32();
                    self.renderer.set_reverb_pb_base(reverb);
                    Self::ack(out, sync);
                }
                // Render: frame count and output volume in the command word, then the left and
                // right output addresses and two words this version ignores. Takes over the mail
                // flow until the frames are done.
                0x02 => {
                    self.frames_requested = (word >> 16) & 0xFF;
                    let left = self.read32();
                    let right = self.read32();
                    self.read32();
                    self.read32();
                    self.renderer.set_output(extra, left, right);
                    self.frame = 0;
                    self.voice = 0;
                    self.render(mem, out);
                    return;
                }
                0x0D => {
                    self.read32();
                    Self::ack(out, sync);
                }
                // Base of the area standing in for audio RAM.
                0x0E => {
                    let base = self.read32();
                    self.renderer.set_aram_base(base);
                    Self::ack(out, sync);
                }
                _ => {
                    self.halt(format!("command {command:#04x} ({word:08x})"));
                    return;
                }
            }
        }
    }

    fn render(&mut self, mem: Mem, out: &mut Vec<Mail>) {
        if !self.rendering() {
            return;
        }
        while self.frame < self.frames_requested {
            if self.voice == 0 {
                self.renderer.set_effects(crate::effects::on());
                self.renderer.prepare_frame(mem);
            }
            let voices = (self.voices_per_frame as u32).min((self.voice_flags.len() as u32) << 4);
            while self.voice < voices {
                // Wait for the game to release this voice's group.
                if self.voice >= self.sync_max_voice {
                    return;
                }
                let flags = self.voice_flags[(self.voice >> 4) as usize];
                if flags & (1 << (15 - (self.voice & 15))) != 0 {
                    self.renderer.add_voice(mem, self.voice as u16);
                }
                self.voice += 1;
            }
            Self::ack(out, 0xFF00 | self.frame as u16);
            self.renderer.finalize_frame(mem);
            self.voice = 0;
            self.sync_max_voice = 0;
            self.frame += 1;
        }
        out.push((DSP_FRAME_END, true));
        self.can_execute = false;
    }
}

#[cfg(test)]
mod tests;
