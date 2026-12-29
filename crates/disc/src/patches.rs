//! Files served in place of the disc's own, or beside them.
//!
//! The game finds a file by the offset and size in the disc's file table, so a replacement gets a
//! place of its own after the disc's last file, and the table says so.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::{Error, Fst, Result};

/// Reads and places are whole blocks of this many bytes.
const BLOCK: u64 = 0x8000;

#[derive(Debug, Clone, Default)]
pub struct Patches {
    /// The file table the game is given.
    pub table: Vec<u8>,
    /// The replacements on the host, by the path in the table.
    pub files: HashMap<String, PathBuf>,
}

impl Patches {
    /// `roots` are folders laid out as the disc's `files`. The last one holding a file wins, but a
    /// file that is `taken` stays as `table` has it.
    pub fn new(table: Vec<u8>, roots: &[PathBuf], taken: impl Fn(&str) -> bool) -> Result<Patches> {
        let mut table = crate::added::with_added(table, roots)?;
        let fst = Fst::parse(&table)?;
        let mut next = fst.files.iter().map(|file| file.offset + u64::from(file.size)).max().unwrap_or(0);
        let mut files = HashMap::new();
        for file in fst.files.iter().filter(|file| !taken(&file.path)) {
            let found = roots.iter().rev().find_map(|root| {
                let path = root.join(&file.path);
                let data = std::fs::metadata(&path).ok().filter(|data| data.is_file())?;
                Some((path, data.len()))
            });
            let Some((path, len)) = found else { continue };
            next = next.next_multiple_of(BLOCK);
            let (Ok(offset), Ok(size)) = (u32::try_from(next >> 2), u32::try_from(len)) else {
                return Err(Error::Format(format!("{} is too large to serve", path.display())));
            };
            let entry = file.entry * 12;
            table[entry + 4..entry + 8].copy_from_slice(&offset.to_be_bytes());
            table[entry + 8..entry + 12].copy_from_slice(&size.to_be_bytes());
            next += len;
            files.insert(file.path.clone(), path);
        }
        Ok(Patches { table, files })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A root holding the files "a" (10 bytes at 0x400) and "b" (20 bytes at 0x800).
    fn table() -> Vec<u8> {
        let words: [u32; 9] = [0x0100_0000, 0, 3, 1, 0x100, 10, 3, 0x200, 20];
        let mut table: Vec<u8> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
        table.extend_from_slice(b"\0a\0b\0");
        table
    }

    #[test]
    fn a_replacement_moves_behind_the_disc_and_its_neighbour_stays() {
        let root = std::env::temp_dir().join(format!("sb4-patches-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a"), [7; 33]).unwrap();
        let patches = Patches::new(table(), &[root.clone()], |_| false).unwrap();
        std::fs::remove_dir_all(&root).unwrap();

        let fst = Fst::parse(&patches.table).unwrap();
        assert_eq!((fst.files[0].offset, fst.files[0].size), (BLOCK, 33));
        assert_eq!((fst.files[1].offset, fst.files[1].size), (0x800, 20));
        assert_eq!(patches.files.keys().collect::<Vec<_>>(), ["a"]);
    }

    /// A root holding the folder "d" with the file "a" in it, and the file "b".
    fn table_with_folder() -> Vec<u8> {
        let words: [u32; 12] = [0x0100_0000, 0, 4, 0x0100_0001, 0, 3, 3, 0x100, 10, 5, 0x200, 20];
        let mut table: Vec<u8> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
        table.extend_from_slice(b"\0d\0a\0b\0");
        table
    }

    #[test]
    fn a_file_the_disc_lacks_joins_its_folder() {
        let root = std::env::temp_dir().join(format!("sb4-added-{}", std::process::id()));
        std::fs::create_dir_all(root.join("d")).unwrap();
        std::fs::create_dir_all(root.join("icons")).unwrap();
        std::fs::write(root.join("d/new"), [7; 33]).unwrap();
        std::fs::write(root.join("icons/own"), [7; 5]).unwrap();
        std::fs::write(root.join("read me"), [7; 5]).unwrap();
        let patches = Patches::new(table_with_folder(), &[root.clone()], |_| false).unwrap();
        std::fs::remove_dir_all(&root).unwrap();

        let files: Vec<_> = Fst::parse(&patches.table).unwrap().files.into_iter().map(|file| (file.path, file.offset, file.size)).collect();
        assert_eq!(files, [("d/a".into(), 0x400, 10), ("d/new".into(), BLOCK, 33), ("b".into(), 0x800, 20)]);
        assert_eq!(patches.files.keys().collect::<Vec<_>>(), ["d/new"]);
    }

    #[test]
    fn without_replacements_the_table_is_the_discs() {
        let patches = Patches::new(table(), &[PathBuf::from("no such folder")], |_| false).unwrap();
        assert_eq!(patches.table, table());
        assert!(patches.files.is_empty());
    }
}
