//! DOL executable loader.
//!
//! A DOL is a 0x100-byte header describing up to 7 text and 11 data sections (file offset, load
//! address, size), the BSS range, and the entry point, followed by the section contents.
#![forbid(unsafe_code)]

use std::fmt;

pub const TEXT_SECTIONS: usize = 7;
pub const DATA_SECTIONS: usize = 11;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    Text,
    Data,
}

#[derive(Debug, Clone, Copy)]
pub struct Section {
    pub kind: SectionKind,
    /// Index within its kind (text 0..7, data 0..11).
    pub index: usize,
    pub file_offset: u32,
    pub address: u32,
    pub size: u32,
}

impl Section {
    pub fn end(&self) -> u32 {
        self.address + self.size
    }
    pub fn contains(&self, addr: u32) -> bool {
        addr >= self.address && addr < self.end()
    }
    pub fn name(&self) -> String {
        match self.kind {
            SectionKind::Text => format!("text{}", self.index),
            SectionKind::Data => format!("data{}", self.index),
        }
    }
}

#[derive(Debug)]
pub struct DolError(pub String);

impl fmt::Display for DolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DolError {}

#[derive(Debug, Clone)]
pub struct Dol {
    pub sections: Vec<Section>,
    pub bss_address: u32,
    pub bss_size: u32,
    pub entry: u32,
    data: Vec<u8>,
}

fn be32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes(b[off..off + 4].try_into().unwrap())
}

impl Dol {
    pub fn parse(data: Vec<u8>) -> Result<Dol, DolError> {
        if data.len() < 0x100 {
            return Err(DolError("file is smaller than a DOL header".into()));
        }
        let mut sections = Vec::new();
        for i in 0..TEXT_SECTIONS + DATA_SECTIONS {
            let file_offset = be32(&data, i * 4);
            let address = be32(&data, 0x48 + i * 4);
            let size = be32(&data, 0x90 + i * 4);
            if size == 0 {
                continue;
            }
            let (kind, index) =
                if i < TEXT_SECTIONS { (SectionKind::Text, i) } else { (SectionKind::Data, i - TEXT_SECTIONS) };
            let section = Section { kind, index, file_offset, address, size };
            if file_offset as u64 + size as u64 > data.len() as u64 {
                return Err(DolError(format!("{} extends past the end of the file", section.name())));
            }
            if !(0x8000_0000..0x8180_0000).contains(&address) || address.checked_add(size).is_none() {
                return Err(DolError(format!(
                    "{} has load address {address:#010x} outside MEM1; not a Wii/GameCube DOL?",
                    section.name()
                )));
            }
            sections.push(section);
        }
        if !sections.iter().any(|s| s.kind == SectionKind::Text) {
            return Err(DolError("DOL has no text sections".into()));
        }
        let entry = be32(&data, 0xE0);
        let dol = Dol { sections, bss_address: be32(&data, 0xD8), bss_size: be32(&data, 0xDC), entry, data };
        if !dol.is_code(entry) {
            return Err(DolError(format!("entry point {entry:#010x} is not inside a text section")));
        }
        Ok(dol)
    }

    pub fn text_sections(&self) -> impl Iterator<Item = &Section> {
        self.sections.iter().filter(|s| s.kind == SectionKind::Text)
    }

    pub fn data_sections(&self) -> impl Iterator<Item = &Section> {
        self.sections.iter().filter(|s| s.kind == SectionKind::Data)
    }

    pub fn section_bytes(&self, section: &Section) -> &[u8] {
        &self.data[section.file_offset as usize..(section.file_offset + section.size) as usize]
    }

    pub fn section_at(&self, addr: u32) -> Option<&Section> {
        self.sections.iter().find(|s| s.contains(addr))
    }

    /// True if `addr` is a word-aligned address inside a text section.
    pub fn is_code(&self, addr: u32) -> bool {
        addr & 3 == 0 && self.text_sections().any(|s| s.contains(addr))
    }

    /// Reads a big-endian word from initialized section data.
    pub fn read_u32(&self, addr: u32) -> Option<u32> {
        let s = self.section_at(addr)?;
        let off = (addr - s.address) as usize;
        let bytes = self.section_bytes(s).get(off..off + 4)?;
        Some(u32::from_be_bytes(bytes.try_into().unwrap()))
    }

    /// Iterates `(address, word)` over a section's whole words.
    pub fn words<'a>(&'a self, section: &'a Section) -> impl Iterator<Item = (u32, u32)> + 'a {
        self.section_bytes(section)
            .chunks_exact(4)
            .enumerate()
            .map(move |(i, c)| (section.address + 4 * i as u32, u32::from_be_bytes(c.try_into().unwrap())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build() -> Vec<u8> {
        let mut d = vec![0u8; 0x100];
        let put = |d: &mut Vec<u8>, off: usize, v: u32| d[off..off + 4].copy_from_slice(&v.to_be_bytes());
        // text0: 8 bytes at 0x80004000, file offset 0x100
        put(&mut d, 0x00, 0x100);
        put(&mut d, 0x48, 0x8000_4000);
        put(&mut d, 0x90, 8);
        // data0: 4 bytes at 0x80005000, file offset 0x108
        put(&mut d, 0x1C, 0x108);
        put(&mut d, 0x64, 0x8000_5000);
        put(&mut d, 0xAC, 4);
        put(&mut d, 0xD8, 0x8000_6000);
        put(&mut d, 0xDC, 0x20);
        put(&mut d, 0xE0, 0x8000_4000);
        d.extend(0x3860_0001u32.to_be_bytes());
        d.extend(0x4E80_0020u32.to_be_bytes());
        d.extend(0x8000_4004u32.to_be_bytes());
        d
    }

    #[test]
    fn parses_sections() {
        let dol = Dol::parse(build()).unwrap();
        assert_eq!(dol.sections.len(), 2);
        assert_eq!(dol.entry, 0x8000_4000);
        assert_eq!(dol.read_u32(0x8000_4004), Some(0x4E80_0020));
        assert_eq!(dol.read_u32(0x8000_5000), Some(0x8000_4004));
        assert_eq!(dol.read_u32(0x8000_6000), None);
        assert!(dol.is_code(0x8000_4004));
        assert!(!dol.is_code(0x8000_5000));
        let text = dol.text_sections().next().unwrap();
        assert_eq!(dol.words(text).count(), 2);
    }

    #[test]
    fn rejects_truncated() {
        let mut d = build();
        d.truncate(0x104);
        assert!(Dol::parse(d).is_err());
    }
}
