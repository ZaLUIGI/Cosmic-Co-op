//! The partition's boot header and file-system table (FST).

use crate::wii::PartitionReader;
use crate::{Error, Result};

fn be32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes(b[off..off + 4].try_into().unwrap())
}

/// Offsets from the partition's boot header (`boot.bin`). All are partition-relative bytes.
#[derive(Debug, Clone, Copy)]
pub struct BootInfo {
    pub dol_offset: u64,
    pub fst_offset: u64,
    pub fst_size: u64,
}

impl BootInfo {
    pub fn read(part: &mut PartitionReader) -> Result<BootInfo> {
        let b = part.read_vec(0x420, 12)?;
        // On Wii discs these three fields are stored shifted right by two.
        Ok(BootInfo {
            dol_offset: (be32(&b, 0) as u64) << 2,
            fst_offset: (be32(&b, 4) as u64) << 2,
            fst_size: (be32(&b, 8) as u64) << 2,
        })
    }
}

#[derive(Debug, Clone)]
pub struct FstFile {
    /// Forward-slash path relative to the disc's file root.
    pub path: String,
    pub offset: u64,
    pub size: u32,
    /// Its place among the table's entries.
    pub entry: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Fst {
    pub dirs: Vec<String>,
    pub files: Vec<FstFile>,
}

impl Fst {
    pub fn read(part: &mut PartitionReader, boot: &BootInfo) -> Result<Fst> {
        if boot.fst_size < 12 || boot.fst_size > 64 << 20 {
            return Err(Error::Format(format!("implausible FST size {:#x}", boot.fst_size)));
        }
        let data = part.read_vec(boot.fst_offset, boot.fst_size as usize)?;
        Fst::parse(&data)
    }

    /// Parses a Wii FST: 12-byte entries (type, 24-bit name offset, offset/parent, size/next)
    /// followed by the name string table. Entry 0 is the root; its size is the entry count.
    pub fn parse(data: &[u8]) -> Result<Fst> {
        if data.len() < 12 {
            return Err(Error::Format("FST too small".into()));
        }
        let total = be32(data, 8) as usize;
        let names = total.checked_mul(12).filter(|&n| n <= data.len()).ok_or_else(|| {
            Error::Format(format!("FST entry count {total} does not fit in {} bytes", data.len()))
        })?;
        let name_at = |off: usize| -> Result<String> {
            let start = names + off;
            let rest = data.get(start..).ok_or_else(|| Error::Format("FST name out of range".into()))?;
            let end = rest.iter().position(|&c| c == 0).unwrap_or(rest.len());
            Ok(sanitize(&String::from_utf8_lossy(&rest[..end])))
        };

        let mut fst = Fst::default();
        // The bytes of all the paths made so far: a table of directories inside directories, each
        // entry one more name on its parent's path, would otherwise cost the square of its length.
        let mut path_bytes = 0usize;
        // (path, index one past the directory's last entry)
        let mut stack: Vec<(String, usize)> = Vec::new();
        for i in 1..total {
            while stack.last().is_some_and(|&(_, end)| i >= end) {
                stack.pop();
            }
            let e = &data[i * 12..i * 12 + 12];
            let name = name_at((be32(e, 0) & 0x00FF_FFFF) as usize)?;
            let parent = stack.last().map(|(p, _)| p.as_str()).unwrap_or("");
            let path = if parent.is_empty() { name } else { format!("{parent}/{name}") };
            path_bytes += path.len();
            if path.len() > MOST_PATH || path_bytes > MOST_PATH_BYTES {
                return Err(Error::Format("FST paths are too long to be a disc's".into()));
            }
            if e[0] != 0 {
                let end = be32(e, 8) as usize;
                if end <= i || end > total {
                    return Err(Error::Format(format!("FST directory {path} has bad extent")));
                }
                fst.dirs.push(path.clone());
                stack.push((path, end));
            } else {
                fst.files.push(FstFile { path, offset: (be32(e, 4) as u64) << 2, size: be32(e, 8), entry: i });
            }
        }
        Ok(fst)
    }
}

/// The longest path of a disc's file the table may hold (the game's own are under 100 bytes), and
/// the most all of its paths may come to.
const MOST_PATH: usize = 1024;
const MOST_PATH_BYTES: usize = 256 << 20;

/// Names Windows opens as a device whatever the folder or extension: writing a file of one of
/// them writes to the device and leaves no file.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && matches!(stem.as_bytes()[3], b'0'..=b'9'))
}

/// The FST `data` with some files given another place and size: `moved` holds, for a file's
/// number in [`Fst::files`] order, its new offset (a multiple of 4, below 16 GiB) and size.
/// The tree and the names stay as they are, so the game finds each file under its own name
/// and reads it from the new place.
pub fn with_files_moved(data: &[u8], moved: &std::collections::HashMap<usize, (u64, u32)>) -> Result<Vec<u8>> {
    if data.len() < 12 {
        return Err(Error::Format("FST too small".into()));
    }
    let total = be32(data, 8) as usize;
    if total.checked_mul(12).is_none_or(|n| n > data.len()) {
        return Err(Error::Format(format!("FST entry count {total} does not fit in {} bytes", data.len())));
    }
    let mut out = data.to_vec();
    let mut file = 0;
    for i in 1..total {
        if data[i * 12] != 0 {
            continue;
        }
        if let Some(&(offset, size)) = moved.get(&file) {
            if offset % 4 != 0 || offset >> 2 > u64::from(u32::MAX) {
                return Err(Error::Format(format!("offset {offset:#x} cannot be written in an FST")));
            }
            out[i * 12 + 4..i * 12 + 8].copy_from_slice(&((offset >> 2) as u32).to_be_bytes());
            out[i * 12 + 8..i * 12 + 12].copy_from_slice(&size.to_be_bytes());
        }
        file += 1;
    }
    Ok(out)
}

/// One entry of an FST as it is laid out anew: its name (a place in the names already there, or
/// new), and a folder's entries or a file's place.
enum Node {
    Dir { name: Name, children: Vec<Node> },
    File { name: Name, offset: u32, size: u32, number: Option<usize> },
}

enum Name {
    /// At this offset in the table's names.
    Old(u32),
    New(Vec<u8>),
}

impl Node {
    fn name<'a>(&'a self, names: &'a [u8]) -> &'a [u8] {
        let name = match self {
            Node::Dir { name, .. } | Node::File { name, .. } => name,
        };
        match name {
            Name::Old(at) => {
                let rest = names.get(*at as usize..).unwrap_or(&[]);
                &rest[..rest.iter().position(|&c| c == 0).unwrap_or(rest.len())]
            }
            Name::New(bytes) => bytes,
        }
    }
}

/// The FST `data` with some files moved, as [`with_files_moved`], and new files added: `added`
/// holds each one's path from the files' root (`ObjectData/New.arc`), its offset (a multiple of
/// 4, below 16 GiB) and its size. A folder the path names is made where there is none; one
/// there is found in any letter case, as the game finds a file (Nintendo's
/// `DVDConvertPathToEntrynum` compares names so). A new entry goes after its folder's others,
/// so every file the disc has keeps its name, place and number. Refused: a path where a file is
/// in the way of a folder, or a folder of a file, or one the table has already.
pub fn with_files_added(data: &[u8], moved: &std::collections::HashMap<usize, (u64, u32)>, added: &[(String, u64, u32)]) -> Result<Vec<u8>> {
    if data.len() < 12 {
        return Err(Error::Format("FST too small".into()));
    }
    let total = be32(data, 8) as usize;
    let names_at = total.checked_mul(12).filter(|&n| n <= data.len() && total > 0).ok_or_else(|| Error::Format(format!("FST entry count {total} does not fit in {} bytes", data.len())))?;
    let names = &data[names_at..];
    // The tree as it is, read the way the game walks it.
    let mut file_number = 0usize;
    let mut root = Vec::new();
    // (folder's entries, the index one past its last)
    let mut stack: Vec<(Vec<Node>, Name, usize)> = Vec::new();
    let mut i = 1;
    while i < total {
        let e = &data[i * 12..i * 12 + 12];
        let name = Name::Old(be32(e, 0) & 0x00FF_FFFF);
        if e[0] != 0 {
            let end = be32(e, 8) as usize;
            let limit = stack.last().map_or(total, |(_, _, end)| *end);
            if end <= i || end > limit {
                return Err(Error::Format(format!("FST directory entry {i} has bad extent")));
            }
            if stack.len() > MOST_PATH {
                return Err(Error::Format("FST folders are too deep to be a disc's".into()));
            }
            stack.push((Vec::new(), name, end));
        } else {
            let node = Node::File { name, offset: be32(e, 4), size: be32(e, 8), number: Some(file_number) };
            file_number += 1;
            stack.last_mut().map_or(&mut root, |(children, _, _)| children).push(node);
        }
        i += 1;
        // Folders that end here are done.
        while stack.last().is_some_and(|(_, _, end)| i >= *end) {
            let (children, name, _) = stack.pop().unwrap();
            let node = Node::Dir { name, children };
            stack.last_mut().map_or(&mut root, |(children, _, _)| children).push(node);
        }
    }
    // The new files, each in its folder.
    let same = |a: &[u8], b: &[u8]| a.eq_ignore_ascii_case(b);
    for (path, offset, size) in added {
        if offset % 4 != 0 || offset >> 2 > u64::from(u32::MAX) {
            return Err(Error::Format(format!("offset {offset:#x} cannot be written in an FST")));
        }
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let Some((last, folders)) = parts.split_last() else {
            return Err(Error::Format(format!("{path:?} names no file")));
        };
        if parts.iter().any(|p| p.contains('\0')) || path.len() > MOST_PATH {
            return Err(Error::Format(format!("{path:?} cannot be a disc's path")));
        }
        let mut here = &mut root;
        for folder in folders {
            let at = here.iter().position(|n| same(n.name(names), folder.as_bytes()));
            let at = match at {
                Some(at) if matches!(here[at], Node::Dir { .. }) => at,
                Some(_) => return Err(Error::Format(format!("{path}: a file of the disc is where its folder {folder} would be"))),
                None => {
                    here.push(Node::Dir { name: Name::New(folder.as_bytes().to_vec()), children: Vec::new() });
                    here.len() - 1
                }
            };
            let Node::Dir { children, .. } = &mut here[at] else { unreachable!() };
            here = children;
        }
        if here.iter().any(|n| same(n.name(names), last.as_bytes())) {
            return Err(Error::Format(format!("{path} is on the disc already")));
        }
        here.push(Node::File { name: Name::New(last.as_bytes().to_vec()), offset: (offset >> 2) as u32, size: *size, number: None });
    }
    // Written out again: the root, then each folder's entries after it.
    let mut entries: Vec<[u8; 12]> = vec![[0; 12]];
    let mut new_names: Vec<u8> = names.to_vec();
    fn put(word: &mut [u8; 12], at: usize, value: u32) {
        word[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    fn name_of(name: &Name, new_names: &mut Vec<u8>) -> Result<u32> {
        match name {
            Name::Old(at) => Ok(*at),
            Name::New(bytes) => {
                let at = new_names.len();
                if at > 0x00FF_FFFF {
                    return Err(Error::Format("the FST's names do not fit in 16 MiB".into()));
                }
                new_names.extend_from_slice(bytes);
                new_names.push(0);
                Ok(at as u32)
            }
        }
    }
    fn write(nodes: &[Node], parent: usize, entries: &mut Vec<[u8; 12]>, new_names: &mut Vec<u8>, moved: &std::collections::HashMap<usize, (u64, u32)>) -> Result<()> {
        for node in nodes {
            let at = entries.len();
            entries.push([0; 12]);
            match node {
                Node::Dir { name, children } => {
                    let name = name_of(name, new_names)?;
                    write(children, at, entries, new_names, moved)?;
                    let end = entries.len() as u32;
                    let word = &mut entries[at];
                    put(word, 0, (1 << 24) | name);
                    put(word, 4, parent as u32);
                    put(word, 8, end);
                }
                Node::File { name, offset, size, number } => {
                    let name = name_of(name, new_names)?;
                    let (offset, size) = match number.and_then(|n| moved.get(&n)) {
                        Some(&(offset, size)) => {
                            if offset % 4 != 0 || offset >> 2 > u64::from(u32::MAX) {
                                return Err(Error::Format(format!("offset {offset:#x} cannot be written in an FST")));
                            }
                            ((offset >> 2) as u32, size)
                        }
                        None => (*offset, *size),
                    };
                    let word = &mut entries[at];
                    put(word, 0, name);
                    put(word, 4, offset);
                    put(word, 8, size);
                }
            }
        }
        Ok(())
    }
    write(&root, 0, &mut entries, &mut new_names, moved)?;
    let count = entries.len() as u32;
    let root_word = &mut entries[0];
    put(root_word, 0, (1 << 24) | (be32(data, 0) & 0x00FF_FFFF));
    put(root_word, 4, be32(data, 4));
    put(root_word, 8, count);
    let mut out: Vec<u8> = entries.concat();
    out.extend_from_slice(&new_names);
    Ok(out)
}

/// Makes one path component safe to create on the host (no separators, no traversal).
pub fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    match cleaned.as_str() {
        "" | "." | ".." => "_".into(),
        // Windows drops the dots and spaces that end a name, so `.. ` would be `..` there.
        _ if is_device_name(&cleaned) => format!("_{cleaned}"),
        _ => match cleaned.trim_end_matches(['.', ' ']).len() {
            kept if kept == cleaned.len() => cleaned,
            kept => format!("{}{}", &cleaned[..kept], "_".repeat(cleaned.len() - kept)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(is_dir: bool, name: u32, a: u32, b: u32) -> Vec<u8> {
        let mut v = (((is_dir as u32) << 24) | name).to_be_bytes().to_vec();
        v.extend(a.to_be_bytes());
        v.extend(b.to_be_bytes());
        v
    }

    #[test]
    fn parses_nested_tree() {
        // root, dir "a" [2..4), file "a/x", file "a/y", file "z"
        let strings = b"\0a\0x\0y\0z\0";
        let mut data = Vec::new();
        data.extend(entry(true, 0, 0, 5));
        data.extend(entry(true, 1, 0, 4));
        data.extend(entry(false, 3, 0x100, 10));
        data.extend(entry(false, 5, 0x200, 20));
        data.extend(entry(false, 7, 0x300, 30));
        data.extend_from_slice(strings);
        let fst = Fst::parse(&data).unwrap();
        assert_eq!(fst.dirs, vec!["a"]);
        let paths: Vec<_> = fst.files.iter().map(|f| (f.path.as_str(), f.offset, f.size)).collect();
        assert_eq!(paths, vec![("a/x", 0x400, 10), ("a/y", 0x800, 20), ("z", 0xC00, 30)]);
    }

    #[test]
    fn moved_files_keep_their_names_and_take_their_new_place() {
        let strings = b"\0a\0x\0y\0z\0";
        let mut data = Vec::new();
        data.extend(entry(true, 0, 0, 5));
        data.extend(entry(true, 1, 0, 4));
        data.extend(entry(false, 3, 0x100, 10));
        data.extend(entry(false, 5, 0x200, 20));
        data.extend(entry(false, 7, 0x300, 30));
        data.extend_from_slice(strings);
        let moved = std::collections::HashMap::from([(1, (0x1_0000_0000, 99))]);
        let fst = Fst::parse(&with_files_moved(&data, &moved).unwrap()).unwrap();
        let paths: Vec<_> = fst.files.iter().map(|f| (f.path.as_str(), f.offset, f.size)).collect();
        assert_eq!(paths, vec![("a/x", 0x400, 10), ("a/y", 0x1_0000_0000, 99), ("z", 0xC00, 30)]);
        assert!(with_files_moved(&data, &std::collections::HashMap::from([(0, (2, 1))])).is_err());
    }

    #[test]
    fn added_files_go_into_their_folders_and_the_disc_keeps_its_own() {
        // root, dir "a" [2..4), file "a/x", file "a/y", file "z"
        let strings = b"\0a\0x\0y\0z\0";
        let mut data = Vec::new();
        data.extend(entry(true, 0, 0, 5));
        data.extend(entry(true, 1, 0, 4));
        data.extend(entry(false, 3, 0x100, 10));
        data.extend(entry(false, 5, 0x200, 20));
        data.extend(entry(false, 7, 0x300, 30));
        data.extend_from_slice(strings);
        // y moved; a new file in "a" (named in other letters), one at the root, and one in two
        // new folders.
        let moved = std::collections::HashMap::from([(1, (0x8000, 21)), (2, (0x10000, 31))]);
        let added = [("A/new.arc".to_string(), 0x20000, 5), ("top.bin".to_string(), 0x28000, 6), ("/b/c/deep.arc".to_string(), 0x30000, 7)];
        let out = with_files_added(&data, &moved, &added).unwrap();
        let fst = Fst::parse(&out).unwrap();
        assert_eq!(fst.dirs, vec!["a", "b", "b/c"]);
        let paths: Vec<_> = fst.files.iter().map(|f| (f.path.as_str(), f.offset, f.size)).collect();
        assert_eq!(paths, vec![("a/x", 0x400, 10), ("a/y", 0x8000, 21), ("a/new.arc", 0x20000, 5), ("z", 0x10000, 31), ("top.bin", 0x28000, 6), ("b/c/deep.arc", 0x30000, 7)]);
        // Every folder's entries end where it says, and each says its parent.
        let word = |i: usize, at: usize| be32(&out, i * 12 + at);
        // root, a, a/x, a/y, a/new.arc, z, top.bin, b, b/c, b/c/deep.arc
        assert_eq!(word(0, 8), 10, "the root counts every entry");
        assert_eq!((word(1, 4), word(1, 8)), (0, 5), "a: parent root, ends after a/new.arc");
        assert_eq!((word(7, 4), word(7, 8)), (0, 10), "b");
        assert_eq!((word(8, 4), word(8, 8)), (7, 10), "b/c: parent b");
        // The names the disc had are where they were.
        assert_eq!(&out[10 * 12..10 * 12 + strings.len()], strings);
        // Nothing added: the same table as moving alone makes.
        assert_eq!(with_files_added(&data, &moved, &[]).unwrap(), with_files_moved(&data, &moved).unwrap());

        // A file where a folder is wanted, a folder where a file is, a file there already.
        assert!(with_files_added(&data, &moved, &[("z/inside.arc".into(), 0x8000, 1)]).is_err());
        assert!(with_files_added(&data, &moved, &[("A".into(), 0x8000, 1)]).is_err());
        assert!(with_files_added(&data, &moved, &[("a/X".into(), 0x8000, 1)]).is_err());
        assert!(with_files_added(&data, &moved, &[("a/odd".into(), 0x8001, 1)]).is_err());
    }

    #[test]
    fn sanitizes_traversal() {
        assert_eq!(sanitize(".."), "_");
        assert_eq!(sanitize(".. "), "___", "Windows would read this as a way up");
        assert_eq!(sanitize("a. "), "a__");
        assert_eq!(sanitize(". ."), "___");
        assert_eq!(sanitize("a/b"), "a_b");
        assert_eq!(sanitize("ok.arc"), "ok.arc");
    }

    #[test]
    fn a_name_windows_opens_as_a_device_is_not_one() {
        for name in ["NUL", "nul.txt", "Con", "AUX.bin", "COM1", "lpt9.x", "NUL .txt", "PRN"] {
            assert_eq!(sanitize(name), format!("_{name}"));
        }
        for name in ["NULL", "COM", "COM10", "console.bin", "lpt", "ok.nul"] {
            assert_eq!(sanitize(name), name);
        }
    }

    #[test]
    fn directories_inside_directories_without_end_are_refused_before_they_cost_the_square() {
        // 60,000 entries, each a directory inside the one before it, all called "a": the last path is 120,000 bytes long.
        let n = 60_000usize;
        let mut data = entry(true, 0, 0, n as u32 + 1);
        for _ in 1..=n {
            data.extend(entry(true, 0, 0, n as u32 + 1));
        }
        data.extend_from_slice(b"a\0");
        let started = std::time::Instant::now();
        assert!(Fst::parse(&data).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn a_name_that_points_past_the_table_or_an_entry_that_points_back_is_refused() {
        let mut data = entry(true, 0, 0, 3);
        data.extend(entry(false, 0x00FF_FFFF, 0, 1));
        data.extend(entry(true, 0, 0, 1));
        data.extend_from_slice(b"\0");
        assert!(Fst::parse(&data).is_err());
        let mut data = entry(true, 0, 0, u32::MAX);
        data.extend_from_slice(&[0; 24]);
        assert!(Fst::parse(&data).is_err());
    }
}
