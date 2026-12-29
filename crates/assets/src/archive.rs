//! The two archive containers found on the disc: RARC (most `.arc` files) and U8.
//! Either may be wrapped in Yaz0.

use crate::{be, yaz0};

/// One file inside an [`Archive`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveFile {
    /// Path inside the archive with `/` separators, without the root folder's name.
    pub path: String,
    start: usize,
    len: usize,
}

impl ArchiveFile {
    /// The file name without its folders.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// Lower-case extension without the dot, or an empty string.
    pub fn extension(&self) -> String {
        match self.name().rsplit_once('.') {
            Some((_, ext)) => ext.to_ascii_lowercase(),
            None => String::new(),
        }
    }
}

/// An opened archive: the decompressed bytes plus a flat list of the files inside.
#[derive(Clone, Debug)]
pub struct Archive {
    data: Vec<u8>,
    pub files: Vec<ArchiveFile>,
}

const MAX_DEPTH: usize = 24;
const MAX_ENTRIES: usize = 200_000;

impl Archive {
    /// Opens RARC or U8 data, decompressing Yaz0 first when needed.
    pub fn open(bytes: Vec<u8>) -> Option<Archive> {
        let data = yaz0::decode_if_needed(bytes)?;
        let files = match data.get(..4)? {
            b"RARC" => read_rarc(&data)?,
            [0x55, 0xAA, 0x38, 0x2D] => read_u8(&data)?,
            _ => return None,
        };
        Some(Archive { data, files })
    }

    pub fn bytes(&self, file: &ArchiveFile) -> &[u8] {
        &self.data[file.start..file.start + file.len]
    }

    pub fn bytes_mut(&mut self, file: &ArchiveFile) -> &mut [u8] {
        &mut self.data[file.start..file.start + file.len]
    }

    /// The whole archive, decompressed.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The first file whose path ends with `suffix`, ignoring ASCII case.
    pub fn find_suffix(&self, suffix: &str) -> Option<&ArchiveFile> {
        let suffix = suffix.to_ascii_lowercase();
        self.files
            .iter()
            .find(|f| f.path.to_ascii_lowercase().ends_with(&suffix))
    }

    /// Every file with the given lower-case extension.
    pub fn with_extension<'a>(
        &'a self,
        ext: &'a str,
    ) -> impl Iterator<Item = &'a ArchiveFile> + 'a {
        self.files.iter().filter(move |f| f.extension() == ext)
    }
}

fn read_rarc(d: &[u8]) -> Option<Vec<ArchiveFile>> {
    const HEADER: usize = 0x20;
    let data_start = (be::u32(d, 0x0C)? as usize).checked_add(HEADER)?;
    let node_count = be::u32(d, HEADER)? as usize;
    let node_off = (be::u32(d, HEADER + 0x04)? as usize).checked_add(HEADER)?;
    let entry_count = be::u32(d, HEADER + 0x08)? as usize;
    let entry_off = (be::u32(d, HEADER + 0x0C)? as usize).checked_add(HEADER)?;
    let string_off = (be::u32(d, HEADER + 0x14)? as usize).checked_add(HEADER)?;
    if node_count == 0 || node_count > MAX_ENTRIES || entry_count > MAX_ENTRIES {
        return None;
    }

    struct Ctx<'a> {
        d: &'a [u8],
        data_start: usize,
        node_count: usize,
        node_off: usize,
        entry_count: usize,
        entry_off: usize,
        string_off: usize,
        /// The folders read already: a folder is in one place of a tree, and a file that lists one
        /// twice (or lists itself) would otherwise be read once for each way down to it.
        seen: Vec<bool>,
        out: Vec<ArchiveFile>,
    }

    fn walk(c: &mut Ctx, node: usize, prefix: &str, depth: usize) -> Option<()> {
        if depth > MAX_DEPTH || node >= c.node_count || std::mem::replace(&mut c.seen[node], true) {
            return None;
        }
        let n = c.node_off + node * 0x10;
        let count = be::u16(c.d, n + 0x0A)? as usize;
        let first = be::u32(c.d, n + 0x0C)? as usize;
        for i in first..first.checked_add(count)? {
            if i >= c.entry_count {
                return None;
            }
            let e = c.entry_off + i * 0x14;
            let flags_and_name = be::u32(c.d, e + 0x04)?;
            let flags = flags_and_name >> 24;
            let name_off = (flags_and_name & 0x00FF_FFFF) as usize;
            let name = be::cstr(c.d, c.string_off + name_off, 256)?;
            let value = be::u32(c.d, e + 0x08)? as usize;
            let size = be::u32(c.d, e + 0x0C)? as usize;
            if flags & 0x02 != 0 {
                if name != "." && name != ".." {
                    walk(c, value, &format!("{prefix}{name}/"), depth + 1)?;
                }
            } else {
                let start = c.data_start.checked_add(value)?;
                if start.checked_add(size)? <= c.d.len() {
                    c.out.push(ArchiveFile {
                        path: format!("{prefix}{name}"),
                        start,
                        len: size,
                    });
                }
            }
            if c.out.len() > MAX_ENTRIES {
                return None;
            }
        }
        Some(())
    }

    let mut ctx = Ctx {
        d,
        data_start,
        node_count,
        node_off,
        entry_count,
        entry_off,
        string_off,
        seen: vec![false; node_count],
        out: Vec::new(),
    };
    walk(&mut ctx, 0, "", 0)?;
    Some(ctx.out)
}

fn read_u8(d: &[u8]) -> Option<Vec<ArchiveFile>> {
    let root = be::u32(d, 0x04)? as usize;
    let count = be::u32(d, root + 0x08)? as usize;
    if count == 0 || count > MAX_ENTRIES {
        return None;
    }
    let strings = root.checked_add(count.checked_mul(12)?)?;
    let mut out = Vec::new();
    // Open folders as (name, index one past the folder's last node).
    let mut stack: Vec<(String, usize)> = Vec::new();
    for i in 1..count {
        while stack.last().is_some_and(|(_, end)| i >= *end) {
            stack.pop();
        }
        let n = root + i * 12;
        let type_and_name = be::u32(d, n)?;
        let name = be::cstr(d, strings + (type_and_name & 0x00FF_FFFF) as usize, 256)?;
        let value = be::u32(d, n + 4)? as usize;
        let size = be::u32(d, n + 8)? as usize;
        if type_and_name >> 24 == 1 {
            if stack.len() >= MAX_DEPTH || size <= i || size > count {
                return None;
            }
            stack.push((name, size));
        } else if value.checked_add(size)? <= d.len() {
            let mut path = String::new();
            for (folder, _) in &stack {
                path.push_str(folder);
                path.push('/');
            }
            path.push_str(&name);
            out.push(ArchiveFile {
                path,
                start: value,
                len: size,
            });
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use crate::encode::{rarc_build, u8_build, yaz0_encode};
    use super::*;

    fn sample() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("blyt/Main.brlyt", b"layout".to_vec()),
            ("timg/Logo.tpl", vec![1, 2, 3, 4, 5]),
            ("timg/Star.tpl", vec![9; 40]),
            ("Readme.txt", b"hello".to_vec()),
            ("deep/er/still/File.bin", vec![7; 3]),
        ]
    }

    fn check(archive: &Archive) {
        let mut found: Vec<(String, Vec<u8>)> = archive
            .files
            .iter()
            .map(|f| (f.path.clone(), archive.bytes(f).to_vec()))
            .collect();
        found.sort();
        let mut expected: Vec<(String, Vec<u8>)> = sample()
            .into_iter()
            .map(|(p, d)| (p.to_string(), d))
            .collect();
        expected.sort();
        assert_eq!(found, expected);
        let logo = archive.find_suffix("LOGO.TPL").unwrap();
        assert_eq!(logo.name(), "Logo.tpl");
        assert_eq!(logo.extension(), "tpl");
        assert_eq!(archive.with_extension("tpl").count(), 2);
    }

    #[test]
    fn rarc_lists_every_file() {
        check(&Archive::open(rarc_build("Root", &sample())).unwrap());
    }

    #[test]
    fn yaz0_wrapped_rarc_opens() {
        check(&Archive::open(yaz0_encode(&rarc_build("Root", &sample()))).unwrap());
    }

    #[test]
    fn u8_lists_every_file() {
        check(&Archive::open(u8_build(&sample())).unwrap());
    }

    /// A RARC of `depth` folders in a chain, each holding `width` entries that are all the next folder,
    /// and no file: `width` to the power `depth` ways down, to nothing.
    fn rarc_of_many_ways(depth: usize, width: usize) -> Vec<u8> {
        let (nodes, entry_at) = (0x40usize, 0x40 + depth * 0x10);
        let strings = entry_at + (depth * width) * 0x14;
        let mut d = vec![0u8; strings + 4];
        d[..4].copy_from_slice(b"RARC");
        for (at, value) in [(0x20, depth), (0x24, nodes - 0x20), (0x28, depth * width), (0x2C, entry_at - 0x20), (0x34, strings - 0x20)] {
            d[at..at + 4].copy_from_slice(&(value as u32).to_be_bytes());
        }
        for node in 0..depth {
            let n = nodes + node * 0x10;
            let count = if node + 1 < depth { width } else { 0 };
            d[n + 0x0A..n + 0x0C].copy_from_slice(&(count as u16).to_be_bytes());
            d[n + 0x0C..n + 0x10].copy_from_slice(&((node * width) as u32).to_be_bytes());
            for i in 0..count {
                let e = entry_at + (node * width + i) * 0x14;
                d[e + 4..e + 8].copy_from_slice(&0x0200_0000u32.to_be_bytes());
                d[e + 8..e + 12].copy_from_slice(&((node + 1) as u32).to_be_bytes());
            }
        }
        d[strings] = b'a';
        d
    }

    #[test]
    fn folders_with_many_ways_down_to_nothing_end_at_once() {
        let started = std::time::Instant::now();
        // 100 to the 20th ways; each folder is read once, however many entries lead to it.
        let _ = Archive::open(rarc_of_many_ways(20, 100));
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "took {:?}", started.elapsed());
    }

    #[test]
    fn garbage_is_rejected_without_panicking() {
        assert!(Archive::open(vec![]).is_none());
        assert!(Archive::open(b"RARC".to_vec()).is_none());
        assert!(Archive::open(vec![0x55, 0xAA, 0x38, 0x2D, 0xFF, 0xFF, 0xFF, 0xFF]).is_none());
        let good = rarc_build("Root", &sample());
        // Every truncation either fails cleanly or yields a subset of the files.
        for cut in (0..good.len()).step_by(7) {
            let _ = Archive::open(good[..cut].to_vec());
        }
        // Flipping bytes in the directory must never panic either.
        for i in 0x20..0x120.min(good.len()) {
            let mut bad = good.clone();
            bad[i] ^= 0xFF;
            let _ = Archive::open(bad);
        }
    }
}
