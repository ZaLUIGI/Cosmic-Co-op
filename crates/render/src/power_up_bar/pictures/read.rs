//! Bounds-checked big-endian reads.

pub fn byte(d: &[u8], o: usize) -> Option<u8> {
    d.get(o).copied()
}

pub fn be16(d: &[u8], o: usize) -> Option<u16> {
    let b = d.get(o..o.checked_add(2)?)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

pub fn be32(d: &[u8], o: usize) -> Option<u32> {
    let b = d.get(o..o.checked_add(4)?)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn float(d: &[u8], o: usize) -> Option<f32> {
    be32(d, o).map(f32::from_bits)
}

/// A NUL-terminated string of at most `max` bytes.
pub fn string(d: &[u8], o: usize, max: usize) -> Option<String> {
    let tail = d.get(o..)?;
    let tail = &tail[..tail.len().min(max)];
    let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
    Some(String::from_utf8_lossy(&tail[..end]).into_owned())
}

/// The section of a J3D file with this tag, tag and header included.
pub fn section<'a>(d: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let count = be32(d, 0x0C)? as usize;
    let mut at = 0x20;
    for _ in 0..count.min(32) {
        let size = be32(d, at + 4)? as usize;
        if size < 8 {
            return None;
        }
        let s = d.get(at..at.checked_add(size)?)?;
        if &s[..4] == tag {
            return Some(s);
        }
        at += size;
    }
    None
}

/// Reads forward through a display list.
pub struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Cursor { data, at: 0 }
    }

    pub fn u8(&mut self) -> Option<u8> {
        let v = byte(self.data, self.at)?;
        self.at += 1;
        Some(v)
    }

    pub fn u16(&mut self) -> Option<u16> {
        let v = be16(self.data, self.at)?;
        self.at += 2;
        Some(v)
    }
}
