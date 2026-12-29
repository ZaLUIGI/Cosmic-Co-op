//! A console's exported save (`data.bin`), opened with a key the player supplies.
//!
//! A Wii's SD card and Dolphin's "Export Wii Save" both write the save as one archive. Its first
//! 0xF0C0 bytes are the save's title and picture, locked with AES-128 in CBC mode; then comes a
//! header that is not locked (its length, 0x70, the letters `Bk`, the number of files), then each
//! file as a 0x80-byte header (not locked: the magic 0x03ADF17E, the file's length, its kind, its
//! name and the starting value of its lock) and the file's bytes, padded to a multiple of 0x40
//! and locked with that value. What follows (the console's signatures) is not needed here.
//!
//! The lock's key is the console's, so none is stored in this repository (PLAN.md, "No embedded
//! console keys"): like the disc reader's common key, it comes from a file the player supplies,
//! 32 raw bytes (the key, then the starting value of the first lock) or the same as 64 hex
//! digits. The format was written from the published description of the archive, and is tested
//! here against archives the tests build with their own keys; no real console's archive was
//! available to try it on.

use sb4_disc::Aes128;
use std::path::Path;

/// Where the header that starts with "Bk" begins.
pub const BK_AT: usize = 0xF0C0;
/// The header's length, and so where the first file's header is.
const BK_SIZE: usize = 0x80;
const FILE_HEADER_SIZE: usize = 0x80;
const FILE_MAGIC: u32 = 0x03AD_F17E;
/// The files' bytes are padded to this.
const BLOCK: usize = 0x40;
/// A save of a game has a handful of files; more is not one.
const MOST_FILES: usize = 64;
const MOST_FILE_SIZE: usize = 1 << 20;
/// The picture's start in the locked first part, after the title, its size and the checksum.
const PICTURE_AT: usize = 0x20;
const PICTURE_MOST: usize = BK_AT - PICTURE_AT;
/// The title of a game disc's save: 0001 0000, then the game's four letters.
const DISC_GAME: u32 = 0x0001_0000;

/// The two things the player's key file holds.
#[derive(Clone)]
pub struct Key {
    key: [u8; 16],
    start: [u8; 16],
}

/// Never printed, so that a log or a failed test does not carry the player's key.
impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(..)")
    }
}

/// What a locked archive held that the launcher needs.
#[derive(Debug, PartialEq, Eq)]
pub struct Unlocked {
    /// The four letters of the title (`SB4E`), which say the region.
    pub title: [u8; 4],
    /// The save's picture file (banner.bin), when the archive's first part holds one.
    pub picture: Option<Vec<u8>>,
    /// The file called `GameData.bin`.
    pub save: Vec<u8>,
}

/// Why an archive could not be opened.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// What is in the first part is not what a save's title is: the key is not this archive's.
    WrongKey,
    /// The title is of a game that is not this one.
    OtherGame,
    /// The archive has no file called `GameData.bin`.
    NoSave,
    Damaged(&'static str),
}

/// Reads the player's key file: 32 raw bytes, or 64 hex digits.
pub fn load_key(path: &Path) -> Result<Key, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("The key file could not be read ({e})."))?;
    parse_key(&bytes)
}

fn parse_key(bytes: &[u8]) -> Result<Key, String> {
    // (32 bytes that are all hex digits are half a key written out, not a key: a raw key that
    // happens to be is all but impossible.)
    let raw: Vec<u8> = if bytes.len() == 32 && !bytes.iter().all(u8::is_ascii_hexdigit) {
        bytes.to_vec()
    } else {
        let digits: Vec<u8> = bytes.iter().copied().filter(u8::is_ascii_hexdigit).collect();
        if digits.len() != 64 {
            return Err(format!(
                "A save key file is 32 bytes (the key, then the starting value), or 64 hex digits; this one is {} bytes, with {} hex digits.",
                bytes.len(),
                digits.len()
            ));
        }
        digits
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap_or("0"), 16).unwrap_or(0))
            .collect()
    };
    Ok(Key { key: raw[..16].try_into().unwrap(), start: raw[16..].try_into().unwrap() })
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Whether `bytes` start an exported archive: its "Bk" header is where the first 0xF0C0 bytes
/// end, whatever is in them.
pub fn is_archive(bytes: &[u8]) -> bool {
    be32(bytes, BK_AT) == Some(0x70) && bytes.get(BK_AT + 4..BK_AT + 6) == Some(b"Bk")
}

/// Opens an archive: checks that the key fits, and takes out the save and the picture.
pub fn open(bytes: &[u8], key: &Key) -> Result<Unlocked, Failure> {
    let cipher = Aes128::new(&key.key);
    let mut first = bytes.get(..BK_AT).ok_or(Failure::Damaged("it is cut short"))?.to_vec();
    cipher.decrypt_cbc(&key.start, &mut first);
    // The title: 0001 0000 and four letters; the picture's size is the file's own and its
    // first bytes are always the same letters.
    let title_high = be32(&first, 0).ok_or(Failure::WrongKey)?;
    let title_low: [u8; 4] = first[4..8].try_into().unwrap();
    let picture_size = be32(&first, 8).ok_or(Failure::WrongKey)? as usize;
    if title_high != DISC_GAME || !title_low.iter().all(u8::is_ascii_alphanumeric) || picture_size > PICTURE_MOST {
        return Err(Failure::WrongKey);
    }
    if !title_low.starts_with(b"SB4") {
        return Err(Failure::OtherGame);
    }
    let picture = first.get(PICTURE_AT..PICTURE_AT + picture_size).filter(|p| p.starts_with(b"WIBN")).map(<[u8]>::to_vec);

    if !is_archive(bytes) {
        return Err(Failure::Damaged("its file list is missing"));
    }
    let count = be32(bytes, BK_AT + 0xC).ok_or(Failure::Damaged("it is cut short"))? as usize;
    if count == 0 || count > MOST_FILES {
        return Err(Failure::Damaged("its file count is wrong"));
    }
    let mut at = BK_AT + BK_SIZE;
    let mut save = None;
    for _ in 0..count {
        let header = bytes.get(at..at + FILE_HEADER_SIZE).ok_or(Failure::Damaged("it is cut short"))?;
        if be32(header, 0) != Some(FILE_MAGIC) {
            return Err(Failure::Damaged("a file's header is wrong"));
        }
        let size = be32(header, 4).unwrap_or(0) as usize;
        let is_file = header[10] == 1;
        let name = &header[11..11 + 0x45];
        let name = String::from_utf8_lossy(&name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())]).into_owned();
        let start: [u8; 16] = header[0x50..0x60].try_into().unwrap();
        at += FILE_HEADER_SIZE;
        if !is_file {
            continue;
        }
        if size > MOST_FILE_SIZE {
            return Err(Failure::Damaged("a file is too long"));
        }
        let padded = size.div_ceil(BLOCK) * BLOCK;
        let mut data = bytes.get(at..at + padded).ok_or(Failure::Damaged("it is cut short"))?.to_vec();
        at += padded;
        if name.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case(crate::saves::SAVE_FILE)) {
            cipher.decrypt_cbc(&start, &mut data);
            data.truncate(size);
            save = Some(data);
        }
    }
    let save = save.ok_or(Failure::NoSave)?;
    Ok(Unlocked { title: title_low, picture, save })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A key made up for the tests: it is not any console's.
    pub(crate) fn test_key() -> Key {
        Key { key: *b"a made-up key 01", start: *b"made-up start 02" }
    }

    pub(crate) fn other_key() -> Key {
        Key { key: *b"another key 0000", start: *b"made-up start 02" }
    }

    /// Builds an archive the way a console writes it, with `files` as (name, bytes).
    pub(crate) fn build(key: &Key, title: &[u8; 4], picture: &[u8], files: &[(&str, &[u8])]) -> Vec<u8> {
        let cipher = Aes128::new(&key.key);
        let mut first = vec![0u8; BK_AT];
        first[..4].copy_from_slice(&DISC_GAME.to_be_bytes());
        first[4..8].copy_from_slice(title);
        first[8..12].copy_from_slice(&(picture.len() as u32).to_be_bytes());
        first[PICTURE_AT..PICTURE_AT + picture.len()].copy_from_slice(picture);
        cipher.encrypt_cbc(&key.start, &mut first);
        let mut out = first;
        let mut bk = vec![0u8; BK_SIZE];
        bk[..4].copy_from_slice(&0x70u32.to_be_bytes());
        bk[4..8].copy_from_slice(b"Bk\0\x01");
        bk[0xC..0x10].copy_from_slice(&(files.len() as u32).to_be_bytes());
        out.extend(bk);
        for (n, (name, data)) in files.iter().enumerate() {
            let mut header = vec![0u8; FILE_HEADER_SIZE];
            header[..4].copy_from_slice(&FILE_MAGIC.to_be_bytes());
            header[4..8].copy_from_slice(&(data.len() as u32).to_be_bytes());
            header[8] = 0x35;
            header[10] = 1;
            header[11..11 + name.len()].copy_from_slice(name.as_bytes());
            let start: [u8; 16] = std::array::from_fn(|i| (n * 16 + i) as u8 ^ 0x6B);
            header[0x50..0x60].copy_from_slice(&start);
            out.extend(header);
            let mut padded = data.to_vec();
            padded.resize(data.len().div_ceil(BLOCK) * BLOCK, 0);
            cipher.encrypt_cbc(&start, &mut padded);
            out.extend(padded);
        }
        // The console's signatures, which are not read.
        out.extend(vec![0xEE; 0x340]);
        out
    }

    fn picture() -> Vec<u8> {
        let mut p = b"WIBN".to_vec();
        p.resize(0x72A0, 7);
        p
    }

    #[test]
    fn an_archive_built_with_a_key_opens_with_it_and_with_nothing_else() {
        let key = test_key();
        let save: Vec<u8> = (0..0x30A0).map(|i| (i * 7) as u8).collect();
        let bytes = build(&key, b"SB4E", &picture(), &[("other.bin", &[1, 2, 3]), ("GameData.bin", &save)]);
        assert!(is_archive(&bytes));
        let unlocked = open(&bytes, &key).unwrap();
        assert_eq!(unlocked.title, *b"SB4E");
        assert_eq!(unlocked.save, save);
        assert_eq!(unlocked.picture, Some(picture()));
        // Another key opens nothing, and says so rather than giving noise.
        let other = Key { key: *b"another key 0000", ..test_key() };
        assert_eq!(open(&bytes, &other), Err(Failure::WrongKey));
        let other = Key { start: [9; 16], ..test_key() };
        assert_eq!(open(&bytes, &other), Err(Failure::WrongKey));
    }

    #[test]
    fn archives_that_are_not_this_games_or_not_whole_are_said_to_be() {
        let key = test_key();
        let save = vec![5u8; 0x30A0];
        let good = build(&key, b"SB4E", &picture(), &[("GameData.bin", &save)]);
        assert_eq!(open(&build(&key, b"RMGE", &picture(), &[("GameData.bin", &save)]), &key), Err(Failure::OtherGame));
        assert_eq!(open(&build(&key, b"SB4E", &picture(), &[("other.bin", &save)]), &key), Err(Failure::NoSave));
        // Cut short anywhere after the first part.
        for cut in [BK_AT + 10, BK_AT + BK_SIZE + 10, BK_AT + BK_SIZE + FILE_HEADER_SIZE + 100] {
            assert!(matches!(open(&good[..cut], &key), Err(Failure::Damaged(_))), "{cut}");
        }
        assert!(matches!(open(&good[..1000], &key), Err(Failure::Damaged(_))));
        // A file header that is not one, a count that is not one.
        let mut bad = good.clone();
        bad[BK_AT + BK_SIZE] ^= 0xFF;
        assert!(matches!(open(&bad, &key), Err(Failure::Damaged(_))));
        let mut bad = good.clone();
        bad[BK_AT + 0xF] = 0;
        assert!(matches!(open(&bad, &key), Err(Failure::Damaged(_))));
        // No picture in the first part: the save still opens.
        let none = open(&build(&key, b"SB4P", &[], &[("GameData.bin", &save)]), &key).unwrap();
        assert_eq!((none.title, none.picture, none.save), (*b"SB4P", None, save));
    }

    #[test]
    fn a_key_file_is_32_bytes_or_64_hex_digits() {
        let key = test_key();
        let raw: Vec<u8> = key.key.iter().chain(&key.start).copied().collect();
        let parsed = parse_key(&raw).unwrap();
        assert_eq!((parsed.key, parsed.start), (key.key, key.start));
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let spaced = format!("x: {}\ny: {}\n", &hex[..32], &hex[32..]);
        let parsed = parse_key(spaced.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((parsed.key, parsed.start), (key.key, key.start));
        // 16 bytes (a key without its starting value), nothing, and too much are refused, with the count.
        assert!(parse_key(&raw[..16]).unwrap_err().contains("16 bytes"));
        assert!(parse_key(&[]).is_err());
        assert!(parse_key(&[b'a'; 100]).is_err());
    }
}
