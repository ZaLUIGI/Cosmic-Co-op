//! Development aid: single frames of the command stream written to files, and played again.
//!
//! A recording holds everything a frame is drawn from: the registers it starts with, its commands
//! (display lists in place of the calls to them) and the memory they read: textures, palettes,
//! vertex arrays and matrices, each where in the commands it was read. The files are Dolphin's
//! FIFO logs (`.dff`), so the very same frame can be drawn by the port ([`Recording::load`]) and
//! by an emulator of the console, and the two pictures compared: what differs is the drawing, not
//! what the game was doing at the time.
//!
//! `SB4_RECORD=<folder>` with `SB4_RECORD_FRAMES=<n>,<n>,...` (numbers of shown frames, as frame
//! dumps have them) writes `<folder>/<n>.dff`.

use crate::hash::{FastMap, hash_block};
use std::path::PathBuf;

/// Memory is noted in pieces of this many bytes: textures and framebuffer copies lie on them.
const PIECE: u32 = 32;

const FILE_ID: u32 = 0x0D01_F1F0;
const VERSION: u32 = 6;
const HEADER: usize = 128;
const FRAME_INFO: usize = 64;
const UPDATE: usize = 24;
const IS_WII: u32 = 1;
const MEM1: u32 = sb4_runtime::mem::MEM1_SIZE;
const MEM2: u32 = sb4_runtime::mem::MEM2_SIZE;
/// Room in memory the player puts the commands in as it feeds them.
const FIFO_ROOM: u32 = 0x8_0000;

/// What a piece of memory was read as, as the file format has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Read {
    Texture = 1,
    Matrix = 2,
    Vertices = 4,
    Palette = 8,
}

/// Memory as it was when the command at `at` read it.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub at: u32,
    /// Physical address.
    pub address: u32,
    pub kind: u8,
    pub data: Vec<u8>,
}

/// One frame, from after a display copy to the end of the next.
#[derive(Clone, Default)]
pub struct Recording {
    pub bp: Vec<u32>,
    pub cp: Vec<u32>,
    /// Transform memory (0x1000 words), then its registers (0x58).
    pub xf: Vec<u32>,
    pub tmem: Vec<u8>,
    pub commands: Vec<u8>,
    pub updates: Vec<Update>,
    /// What each piece held when it was last noted.
    seen: FastMap<u32, u64>,
}

impl Recording {
    pub fn new(bp: &[u32], cp: &[u32], xf: &[u32], tmem: &[u8]) -> Recording {
        Recording { bp: bp[..256].to_vec(), cp: cp[..256].to_vec(), xf: xf[..0x1058].to_vec(), tmem: tmem.to_vec(), ..Default::default() }
    }

    /// The command about to be added reads `data` at `address`.
    pub fn note(&mut self, kind: Read, address: u32, data: &[u8]) {
        let at = self.commands.len() as u32;
        let address = address & 0x3FFF_FFFF;
        for (n, piece) in data.chunks(PIECE as usize).enumerate() {
            let address = address + n as u32 * PIECE;
            let hash = hash_block(piece, piece.len() as u64);
            if self.seen.insert(address, hash) == Some(hash) {
                continue;
            }
            match self.updates.last_mut() {
                Some(u) if u.at == at && u.kind == kind as u8 && u.address + u.data.len() as u32 == address => u.data.extend_from_slice(piece),
                _ => self.updates.push(Update { at, address, kind: kind as u8, data: piece.to_vec() }),
            }
        }
    }

    pub fn command(&mut self, bytes: &[u8]) {
        self.commands.extend_from_slice(bytes);
    }

    /// Room in main memory that the frame reads nothing from.
    fn fifo_place(&self) -> u32 {
        let free = |from: u32| {
            let to = from + FIFO_ROOM;
            !self.updates.iter().any(|u| u.address < to && u.address + u.data.len() as u32 > from)
        };
        (0x10_0000..MEM1 - FIFO_ROOM).step_by(0x1_0000).find(|&at| free(at)).unwrap_or(0x10_0000)
    }

    pub fn save(&self) -> Vec<u8> {
        let words = |out: &mut Vec<u8>, w: &[u32]| w.iter().for_each(|w| out.extend(w.to_le_bytes()));
        let mut out = vec![0u8; HEADER + FRAME_INFO];
        let place = |out: &mut Vec<u8>, w: &[u32]| {
            let at = out.len() as u64;
            words(out, w);
            at
        };
        let bp = place(&mut out, &self.bp);
        let cp = place(&mut out, &self.cp);
        let xf = place(&mut out, &self.xf[..0x1000]);
        let regs = place(&mut out, &self.xf[0x1000..]);
        let tmem = out.len() as u64;
        out.extend_from_slice(&self.tmem);
        let commands = out.len() as u64;
        out.extend_from_slice(&self.commands);
        let updates = out.len() as u64;
        out.resize(out.len() + UPDATE * self.updates.len(), 0);
        for (n, u) in self.updates.iter().enumerate() {
            let data = out.len() as u64;
            out.extend_from_slice(&u.data);
            let mut e = Vec::with_capacity(UPDATE);
            words(&mut e, &[u.at, u.address]);
            e.extend(data.to_le_bytes());
            words(&mut e, &[u.data.len() as u32, u.kind as u32]);
            let at = updates as usize + n * UPDATE;
            out[at..at + UPDATE].copy_from_slice(&e);
        }
        let mut h = Vec::with_capacity(HEADER);
        words(&mut h, &[FILE_ID, VERSION, 1]);
        for (at, count) in [(bp, 256u32), (cp, 256), (xf, 0x1000), (regs, 0x58), (HEADER as u64, 1)] {
            h.extend(at.to_le_bytes());
            words(&mut h, &[count]);
        }
        words(&mut h, &[IS_WII]);
        h.extend(tmem.to_le_bytes());
        words(&mut h, &[self.tmem.len() as u32, MEM1, MEM2]);
        h.extend(b"SB4E01\0\0");
        out[..h.len()].copy_from_slice(&h);
        let start = self.fifo_place();
        let mut f = Vec::with_capacity(FRAME_INFO);
        f.extend(commands.to_le_bytes());
        words(&mut f, &[self.commands.len() as u32, start, start + FIFO_ROOM - 32]);
        f.extend(updates.to_le_bytes());
        words(&mut f, &[self.updates.len() as u32]);
        out[HEADER..HEADER + f.len()].copy_from_slice(&f);
        out
    }

    /// Reads a file [`Recording::save`] wrote (its one frame).
    pub fn load(file: &[u8]) -> Option<Recording> {
        let word = |at: usize| file.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        let long = |at: usize| file.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
        let words = |at: usize, n: usize| (0..n).map(|i| word(at + 4 * i)).collect::<Option<Vec<u32>>>();
        if word(0)? != FILE_ID {
            return None;
        }
        let mut xf = words(long(36)?, 0x1000)?;
        xf.extend(words(long(48)?, 0x58)?);
        let info = long(60)?;
        let (tmem, tmem_len) = (long(76)?, word(84)? as usize);
        let (at, len) = (long(info)?, word(info + 8)? as usize);
        let (list, count) = (long(info + 20)?, word(info + 28)? as usize);
        let updates = (0..count)
            .map(|n| {
                let e = list + n * UPDATE;
                let (data, len) = (long(e + 8)?, word(e + 16)? as usize);
                Some(Update { at: word(e)?, address: word(e + 4)?, kind: *file.get(e + 20)?, data: file.get(data..data + len)?.to_vec() })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Recording {
            bp: words(long(12)?, 256)?,
            cp: words(long(24)?, 256)?,
            xf,
            tmem: file.get(tmem..tmem + tmem_len)?.to_vec(),
            commands: file.get(at..at + len)?.to_vec(),
            updates,
            seen: FastMap::default(),
        })
    }
}

/// Which frames to write, and the one being written.
pub struct Recorder {
    folder: PathBuf,
    /// Shown frames to write, in order.
    frames: Vec<u64>,
    pub now: Option<(u64, Recording)>,
}

impl Recorder {
    pub fn from_environment() -> Option<Box<Recorder>> {
        let folder = PathBuf::from(std::env::var_os("SB4_RECORD")?);
        let mut frames: Vec<u64> = std::env::var("SB4_RECORD_FRAMES").ok()?.split(',').filter_map(|n| n.trim().parse().ok()).collect();
        frames.sort_unstable();
        Some(Box::new(Recorder { folder, frames, now: None }))
    }

    /// Frame `next` begins after a display copy. Returns whether it is to be written.
    pub fn wants(&mut self, next: u64) -> bool {
        self.frames.retain(|&n| n >= next);
        self.frames.first() == Some(&next)
    }

    /// The frame being written is whole.
    pub fn finish(&mut self) {
        if let Some((number, recording)) = self.now.take() {
            let file = self.folder.join(format!("{number:06}.dff"));
            let _ = std::fs::create_dir_all(&self.folder);
            match std::fs::write(&file, recording.save()) {
                Ok(()) => eprintln!("[gx] frame {number} recorded: {} bytes of commands, {} pieces of memory", recording.commands.len(), recording.updates.len()),
                Err(e) => eprintln!("[gx] frame {number} could not be recorded: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_reads_back_as_it_was() {
        let mut r = Recording::new(&(0..256).collect::<Vec<_>>(), &(256..512).collect::<Vec<_>>(), &(0..0x1100).collect::<Vec<_>>(), &[7; 64]);
        r.note(Read::Texture, 0x8012_0000, &[1; 96]);
        r.command(&[0x61, 0, 0, 0, 0]);
        // Unchanged pieces are not noted again; a changed one is.
        let mut data = [1u8; 96];
        data[40] = 2;
        r.note(Read::Texture, 0x8012_0000, &data);
        r.note(Read::Palette, 0x9000_0020, &[3; 10]);
        r.command(&[0x08, 0x50, 0, 0, 0, 0]);
        assert_eq!(r.updates.len(), 3);
        assert_eq!((r.updates[1].at, r.updates[1].address, r.updates[1].data.len()), (5, 0x12_0020, 32));
        let file = r.save();
        let back = Recording::load(&file).unwrap();
        assert_eq!((back.bp, back.cp, back.xf, back.tmem), (r.bp.clone(), r.cp.clone(), r.xf.clone(), r.tmem.clone()));
        assert_eq!((back.commands, back.updates), (r.commands.clone(), r.updates.clone()));
        assert!(Recording::load(&file[..200]).is_none() && Recording::load(b"nothing").is_none());
    }
}
