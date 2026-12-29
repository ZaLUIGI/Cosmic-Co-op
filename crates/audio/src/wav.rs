//! Writes the game's sound to a WAV file as it plays (a development aid). The header is kept
//! current after every block, so the file is whole whenever the program stops.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

pub struct WavFile {
    file: File,
    rate: u32,
    bytes: u32,
}

impl WavFile {
    pub fn create(path: &Path) -> std::io::Result<WavFile> {
        let mut file = File::create(path)?;
        file.write_all(&header(32_000, 0))?;
        Ok(WavFile { file, rate: 32_000, bytes: 0 })
    }

    /// Appends (left, right) samples. The file's rate is the first block's.
    pub fn push(&mut self, samples: &[[i16; 2]], rate: u32) -> std::io::Result<()> {
        if self.bytes == 0 {
            self.rate = rate;
        }
        let data: Vec<u8> = samples.iter().flat_map(|s| [s[0].to_le_bytes(), s[1].to_le_bytes()]).flatten().collect();
        self.file.seek(SeekFrom::Start(44 + self.bytes as u64))?;
        self.file.write_all(&data)?;
        self.bytes += data.len() as u32;
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header(self.rate, self.bytes))
    }
}

/// A 16-bit stereo PCM header for `bytes` of samples.
fn header(rate: u32, bytes: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    let mut at = 0;
    let mut put = |b: &[u8]| {
        h[at..at + b.len()].copy_from_slice(b);
        at += b.len();
    };
    put(b"RIFF");
    put(&(36 + bytes).to_le_bytes());
    put(b"WAVEfmt ");
    put(&16u32.to_le_bytes());
    put(&1u16.to_le_bytes()); // PCM
    put(&2u16.to_le_bytes()); // channels
    put(&rate.to_le_bytes());
    put(&(rate * 4).to_le_bytes()); // bytes a second
    put(&4u16.to_le_bytes()); // bytes a frame
    put(&16u16.to_le_bytes()); // bits a sample
    put(b"data");
    put(&bytes.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_append_and_the_header_follows() {
        let path = std::env::temp_dir().join(format!("sb4-audio-wav-test-{}.wav", std::process::id()));
        let mut wav = WavFile::create(&path).unwrap();
        wav.push(&[[1, -1], [2, -2]], 48_000).unwrap();
        wav.push(&[[3, -3]], 48_000).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(bytes.len(), 44 + 12);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 36 + 12);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 12);
        let samples: Vec<i16> = bytes[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(samples, [1, -1, 2, -2, 3, -3]);
    }
}
