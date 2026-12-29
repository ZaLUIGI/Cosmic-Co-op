//! Readers for the game's containers and texture headers, shared by the launcher and the tools.
//!
//! Every reader is bounds-checked and returns `None` (or nothing) on data it does not
//! understand; none of them panics on a malformed file.
#![forbid(unsafe_code)]

pub mod archive;
#[cfg(any(test, feature = "encode"))]
pub mod encode;
pub mod textures;
pub mod yaz0;

/// Big-endian reads that return `None` past the end of the data.
pub mod be {
    pub fn u8(d: &[u8], o: usize) -> Option<u8> {
        d.get(o).copied()
    }

    pub fn u16(d: &[u8], o: usize) -> Option<u16> {
        let b = d.get(o..o.checked_add(2)?)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }

    pub fn u32(d: &[u8], o: usize) -> Option<u32> {
        let b = d.get(o..o.checked_add(4)?)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn f32(d: &[u8], o: usize) -> Option<f32> {
        u32(d, o).map(f32::from_bits)
    }

    /// A NUL-terminated string starting at `o`, at most `max` bytes long.
    pub fn cstr(d: &[u8], o: usize, max: usize) -> Option<String> {
        let tail = d.get(o..)?;
        let tail = &tail[..tail.len().min(max)];
        let end = tail.iter().position(|b| *b == 0).unwrap_or(tail.len());
        Some(String::from_utf8_lossy(&tail[..end]).into_owned())
    }
}
