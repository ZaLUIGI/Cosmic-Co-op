//! Finding and checking the player's game files: the disc image, the key file, and an extracted
//! game folder.

use sb4_settings::{GameSettings, Region, unknown_version};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The disc's files the mods turned on replace, for every reader of the game's files.
pub use sb4_disc::{replaced, replaced_in};

/// The result of checking one path, with the sentence shown next to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// Nothing chosen yet.
    Empty,
    /// A neutral remark: neither good nor bad.
    Note(String),
    Good(String),
    /// Usable, but something is worth knowing.
    Warn(String),
    Bad(String),
}

impl Check {
    pub fn is_usable(&self) -> bool {
        matches!(self, Check::Good(_) | Check::Warn(_))
    }

    pub fn message(&self) -> &str {
        match self {
            Check::Empty => "Not set",
            Check::Note(m) | Check::Good(m) | Check::Warn(m) | Check::Bad(m) => m,
        }
    }
}

/// What the first bytes of a disc image say about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscHeader {
    /// The six-character game ID.
    pub id: String,
    /// True when the Wii magic word is present.
    pub is_wii: bool,
    /// Container the image is stored in.
    pub container: &'static str,
}

const WII_MAGIC: u32 = 0x5D1C_9EA3;

/// Reads the game ID from a disc image. The inner disc header starts at byte 0 of a plain ISO
/// and after the container's own header otherwise (byte 512 in a standard WBFS file).
pub fn read_disc_header(path: &Path) -> Result<DiscHeader, String> {
    read_open_disc_header(File::open(path).map_err(|e| format!("Can't open the file: {e}"))?)
}

/// The same for an image that is open already.
fn read_open_disc_header(mut file: File) -> Result<DiscHeader, String> {
    file.seek(SeekFrom::Start(0)).map_err(|e| format!("Can't read the file: {e}"))?;
    let mut start = [0u8; 16];
    file.read_exact(&mut start)
        .map_err(|_| "The file is too small to be a disc image".to_string())?;

    let (container, offset): (&'static str, u64) = match &start[..4] {
        b"WBFS" => {
            // Byte 8 holds log2 of the sector size; the disc header follows the first sector.
            let shift = start[8];
            let sector = if (9..=15).contains(&shift) {
                1u64 << shift
            } else {
                512
            };
            ("WBFS", sector)
        }
        b"RVZ\x01" => ("RVZ", 0x58),
        b"WIA\x01" => ("WIA", 0x58),
        b"CISO" => ("CISO", 0x8000),
        [0x01, 0xC0, 0x0B, 0xB1] => {
            return Err("GCZ images are compressed; convert it to ISO or WBFS first".into());
        }
        _ => ("ISO", 0),
    };

    let mut header = [0u8; 0x20];
    file.seek(SeekFrom::Start(offset))
        .and_then(|_| file.read_exact(&mut header))
        .map_err(|_| "The file is too small to be a disc image".to_string())?;
    let id_bytes = &header[..6];
    if !id_bytes.iter().all(|b| b.is_ascii_alphanumeric()) {
        return Err("This doesn't look like a disc image".into());
    }
    Ok(DiscHeader {
        id: String::from_utf8_lossy(id_bytes).into_owned(),
        is_wii: u32::from_be_bytes([header[0x18], header[0x19], header[0x1A], header[0x1B]])
            == WII_MAGIC,
        container,
    })
}

/// The version of the game that a disc or folder with this game ID is, or what to say of why it is not
/// one that can be used: another game, or a version that is recognised and not supported yet.
fn version_of_id(id: &str, what: &str) -> Result<Region, String> {
    if let Some(region) = Region::from_game_id(id) {
        return Ok(region);
    }
    Err(match unknown_version(id) {
        Some("Korea") => format!("The Korean version is not supported yet ({id})"),
        Some(_) => format!("This version of the game is not supported yet ({id})"),
        None => {
            let known: Vec<&str> = Region::ALL.iter().map(|region| region.game_id()).collect();
            format!("Wrong game: this {what} is {id}, expected Super Mario Galaxy 2 ({})", known.join(", "))
        }
    })
}

pub fn check_disc_image(path: Option<&Path>) -> Check {
    let Some(path) = path else {
        return Check::Empty;
    };
    if !path.is_file() {
        return Check::Bad("File not found".into());
    }
    check_disc_header(read_disc_header(path))
}

/// [`check_disc_image`], for an image that is open already.
pub fn check_open_disc_image(file: File) -> Check {
    check_disc_header(read_open_disc_header(file))
}

fn check_disc_header(header: Result<DiscHeader, String>) -> Check {
    match header {
        Err(why) => Check::Bad(why),
        Ok(h) => match version_of_id(&h.id, "disc") {
            Err(why) => Check::Bad(why),
            Ok(region) if !h.is_wii => Check::Warn(format!("{}, {} found, but the disc header is unusual: {}", h.id, region.name(), h.container)),
            Ok(region) => Check::Good(format!("Game found: {}, {} ({} image)", h.id, region.name(), h.container)),
        },
    }
}

/// The version of the game that a disc image is, where it can be read and is one that is known.
pub fn disc_image_version(path: &Path) -> Option<Region> {
    read_disc_header(path).ok().and_then(|header| Region::from_game_id(&header.id))
}

pub fn check_common_key(path: Option<&Path>) -> Check {
    let Some(path) = path else {
        return Check::Empty;
    };
    match std::fs::metadata(path) {
        Err(_) => Check::Bad("File not found".into()),
        Ok(m) if !m.is_file() => Check::Bad("That is a folder, not a key file".into()),
        // Read as the disc reader reads it: 16 bytes, or the same written out in 32 hex digits.
        Ok(m) if m.len() <= 4096 && sb4_disc::load_key_file(path).is_ok() => Check::Good("Key file found".into()),
        Ok(m) if m.len() > 4096 => Check::Bad(format!("A key file is 16 bytes, or 32 hex digits; this one is {} bytes", m.len())),
        Ok(m) => {
            let digits = std::fs::read(path)
                .map(|bytes| bytes.iter().filter(|b| b.is_ascii_hexdigit()).count())
                .unwrap_or(0);
            Check::Bad(format!(
                "A key file is 16 bytes, or 32 hex digits; this one is {} bytes, with {digits} hex digits",
                m.len()
            ))
        }
    }
}

/// An extracted game on disk: the `files` folder, plus `sys` when it is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameDir {
    pub files: PathBuf,
    pub sys: Option<PathBuf>,
}

/// Folders that exist at the top of the game's file tree.
const KNOWN_FOLDERS: [&str; 4] = ["AudioRes", "LayoutData", "ObjectData", "StageData"];

impl GameDir {
    /// Accepts the folder that holds `files` and `sys`, a Dolphin extraction root (which puts
    /// them under `DATA`), or the `files` folder itself.
    pub fn locate(dir: &Path) -> Option<GameDir> {
        let looks_like_files =
            |d: &Path| KNOWN_FOLDERS.iter().filter(|f| d.join(f).is_dir()).count() >= 2;
        for base in [dir.to_path_buf(), dir.join("DATA")] {
            let files = base.join("files");
            if looks_like_files(&files) {
                let sys = base.join("sys");
                return Some(GameDir {
                    files,
                    sys: sys.is_dir().then_some(sys),
                });
            }
        }
        if looks_like_files(dir) {
            let sys = dir.parent().map(|p| p.join("sys")).filter(|s| s.is_dir());
            return Some(GameDir {
                files: dir.to_path_buf(),
                sys,
            });
        }
        None
    }

    /// The game ID from `sys/boot.bin`, when that file is present.
    pub fn game_id(&self) -> Option<String> {
        let mut id = [0u8; 6];
        File::open(self.sys.as_ref()?.join("boot.bin"))
            .ok()?
            .read_exact(&mut id)
            .ok()?;
        id.iter()
            .all(|b| b.is_ascii_alphanumeric())
            .then(|| String::from_utf8_lossy(&id).into_owned())
    }

    /// The version of the game the folder holds, by its game ID, when it is one that is known.
    pub fn region(&self) -> Option<Region> {
        self.game_id().as_deref().and_then(Region::from_game_id)
    }

    /// The folder that holds `sys` (and `files`, and the partition's `tmd.bin` and `ticket.bin`).
    pub fn root(&self) -> Option<&Path> {
        self.sys.as_deref().and_then(Path::parent)
    }

    pub fn has_executable(&self) -> bool {
        self.sys
            .as_ref()
            .is_some_and(|s| s.join("main.dol").is_file())
    }

    /// Where `rel` is read from: under `files`, or the file of a mod turned on that replaces it.
    pub fn path(&self, rel: &str) -> PathBuf {
        replaced_in(&self.files, rel)
    }

    pub fn read(&self, rel: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(rel)).ok()
    }

    /// Reads `len` bytes at `offset` of a file, without loading the rest of it.
    pub fn read_range(&self, rel: &str, offset: u64, len: usize) -> Option<Vec<u8>> {
        let mut file = File::open(self.path(rel)).ok()?;
        if file.metadata().ok()?.len() < offset.checked_add(len as u64)? {
            return None;
        }
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut out = vec![0u8; len];
        file.read_exact(&mut out).ok()?;
        Some(out)
    }

    pub fn file_size(&self, rel: &str) -> Option<u64> {
        std::fs::metadata(self.path(rel)).ok().map(|m| m.len())
    }

    fn entries(&self, rel: &str, want_dirs: bool) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(self.path(rel))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() == want_dirs))
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        out.sort_by_key(|n| n.to_ascii_lowercase());
        out
    }

    /// File names directly inside a folder, sorted.
    pub fn files_in(&self, rel: &str) -> Vec<String> {
        self.entries(rel, false)
    }

    /// Folder names directly inside a folder, sorted.
    pub fn folders_in(&self, rel: &str) -> Vec<String> {
        self.entries(rel, true)
    }
}

pub fn check_extracted_dir(path: Option<&Path>) -> Check {
    let Some(path) = path else {
        return Check::Empty;
    };
    if !path.is_dir() {
        return Check::Bad("Folder not found".into());
    }
    let Some(game) = GameDir::locate(path) else {
        return Check::Bad(
            "No game files here: pick the folder that holds 'files' and 'sys'".into(),
        );
    };
    let id = game.game_id();
    let region = match id.as_deref().map(|id| version_of_id(id, "folder")) {
        Some(Err(why)) => return Check::Bad(why),
        Some(Ok(region)) => Some(region),
        None => None,
    };
    if !game.has_executable() {
        return Check::Warn("Game data found, but sys/main.dol is missing".into());
    }
    // What the game reads before anything else: without one of these it cannot start.
    let missing: Vec<&str> = match game.root() {
        Some(root) => STARTING_FILES.iter().copied().filter(|name| !std::fs::metadata(root.join(name)).is_ok_and(|m| m.is_file() && m.len() > 0)).collect(),
        None => STARTING_FILES.to_vec(),
    };
    if !missing.is_empty() {
        return Check::Warn(format!(
            "Not a whole extraction: {} missing. Extract the game again.",
            missing.join(", ")
        ));
    }
    match (id, region) {
        (Some(id), Some(region)) => Check::Good(format!("Extracted game found: {id}, {}", region.name())),
        _ => Check::Good("Extracted game found".into()),
    }
}

/// The files beside `files` the game reads as it starts, as Dolphin's "Extract Entire Disc" and
/// the launcher's own extraction lay them out: the disc's header and file list, and the
/// partition's title metadata and ticket (which say which title it is).
const STARTING_FILES: [&str; 5] = ["sys/boot.bin", "sys/bi2.bin", "sys/fst.bin", "tmd.bin", "ticket.bin"];

/// What a game folder lacks of the files its disc lists (`sys/fst.bin`): one sentence naming
/// how many are missing or of another size, and the first of them, or `None` when every file is
/// there at its size (or there is no list to go by). The game reads zeros where a file is
/// missing, and is likely to stop there. Looks at every file, a few thousand, so it is not for
/// every frame.
pub fn missing_files(game: &GameDir) -> Option<String> {
    let list = std::fs::read(game.sys.as_ref()?.join("fst.bin")).ok()?;
    let fst = match sb4_disc::Fst::parse(&list) {
        Ok(fst) => fst,
        Err(e) => return Some(format!("The disc's file list (sys/fst.bin) is damaged ({e}). Extract the game again.")),
    };
    // Not there, or shorter than the disc's list says: the game reads zeros for what is
    // missing. A longer file is read up to the list's size, as a changed file may be. A few
    // thousand files are asked about, which several threads do in a fraction of the time (this
    // is waited for when Play is pressed).
    fn cut_short<'a>(game: &GameDir, files: &'a [sb4_disc::FstFile]) -> Vec<&'a str> {
        files
            .iter()
            .filter(|file| game.file_size(&file.path).is_none_or(|len| len < file.size as u64))
            .map(|file| file.path.as_str())
            .collect()
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 8);
    let share = fst.files.len().div_ceil(threads).max(1);
    let wrong: Vec<&str> = std::thread::scope(|scope| {
        let parts: Vec<_> = fst.files.chunks(share).map(|files| scope.spawn(|| cut_short(game, files))).collect();
        parts.into_iter().flat_map(|part| part.join().unwrap_or_default()).collect()
    });
    let first = wrong.first()?;
    let all = fst.files.len();
    Some(match wrong.len() {
        1 => format!("1 of the disc's {all} files is missing or cut short, such as {first}. Extract the game again."),
        n => format!("{n} of the disc's {all} files are missing or cut short, such as {first}. Extract the game again."),
    })
}

/// The version of the game the player's files are, as the game would take them: the extracted folder's
/// where there is one that is a known version (the game reads its files from a folder), else the
/// disc image's.
pub fn chosen_version(game: &GameSettings) -> Option<Region> {
    match game.extracted_dir.as_deref().and_then(GameDir::locate) {
        Some(folder) => folder.region(),
        None => game.disc_image.as_deref().filter(|image| image.is_file()).and_then(disc_image_version),
    }
}

/// The three checks of the game-files page, and whether together they are enough to play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameChecks {
    pub disc_image: Check,
    pub common_key: Check,
    pub extracted_dir: Check,
}

impl GameChecks {
    pub fn run(game: &GameSettings) -> GameChecks {
        let disc_image = check_disc_image(game.disc_image.as_deref());
        // WIA and RVZ images keep the game's data decrypted: no key is needed to read them.
        let keyless = disc_image.is_usable()
            .then(|| game.disc_image.as_deref().and_then(|path| read_disc_header(path).ok()))
            .flatten()
            .filter(|header| matches!(header.container, "WIA" | "RVZ"));
        // (Whatever key file is set, missing or not: it is not read.)
        let common_key = match keyless {
            Some(header) => Check::Good(format!("No key needed for a {} image", header.container)),
            None => check_common_key(game.common_key.as_deref()),
        };
        GameChecks { disc_image, common_key, extracted_dir: check_extracted_dir(game.extracted_dir.as_deref()) }
    }

    /// The checks with what [`missing_files`] found in the extracted folder: a folder otherwise
    /// good that lacks files of its disc is one to extract again.
    pub fn with_missing_files(mut self, problem: Option<String>) -> GameChecks {
        if let (Check::Good(_), Some(problem)) = (&self.extracted_dir, problem) {
            self.extracted_dir = Check::Warn(problem);
        }
        self
    }

    /// True when the game has what it needs: a complete extracted folder. The game reads its
    /// files from a folder, never from a disc image, which is extracted into one first (the
    /// Game Files screen's Extract Disc).
    pub fn ready(&self) -> bool {
        matches!(self.extracted_dir, Check::Good(_))
    }

    /// True when a disc image is set that can be extracted: it is usable, and so is its key
    /// where it needs one.
    pub fn can_extract(&self) -> bool {
        self.disc_image.is_usable() && self.common_key.is_usable()
    }

    /// One sentence for the title screen.
    pub fn summary(&self) -> String {
        if self.ready() {
            return "Game files ready".into();
        }
        if let Check::Bad(why) | Check::Warn(why) = &self.extracted_dir {
            return format!("Extracted folder: {why}");
        }
        if let Check::Bad(why) = &self.disc_image {
            return format!("Disc image: {why}");
        }
        if self.disc_image.is_usable() && !self.common_key.is_usable() {
            return "Disc image set: add its key file, or an extracted folder".into();
        }
        if self.can_extract() {
            return "Disc image set: choose Extract Disc on the Game Files screen".into();
        }
        "Choose your game files to play".into()
    }
}

/// The game folders the tests that read the game's files may use: the checkout's `extracted`
/// folder, and the folders of the game's other versions (or of another copy) named by the
/// environment variable `FACESHIP_TEST_GAMES`, separated as the system's `PATH` is. A test with
/// none of them found has nothing to check and passes.
#[cfg(test)]
pub(crate) fn test_games() -> Vec<std::path::PathBuf> {
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extracted")];
    folders.extend(std::env::var_os("FACESHIP_TEST_GAMES").iter().flat_map(std::env::split_paths));
    folders.into_iter().filter_map(|folder| GameDir::locate(&folder).map(|_| folder)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sb4-launcher-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn disc_header(id: &[u8; 6], wii: bool) -> Vec<u8> {
        let mut h = vec![0u8; 0x60];
        h[..6].copy_from_slice(id);
        if wii {
            h[0x18..0x1C].copy_from_slice(&WII_MAGIC.to_be_bytes());
        }
        h
    }

    fn write(path: &Path, parts: &[&[u8]]) {
        let mut f = File::create(path).unwrap();
        for part in parts {
            f.write_all(part).unwrap();
        }
    }

    #[test]
    fn wbfs_header_is_read_at_byte_512() {
        let dir = scratch("wbfs");
        let path = dir.join("game.wbfs");
        let mut container = vec![0u8; 512];
        container[..4].copy_from_slice(b"WBFS");
        container[8] = 9;
        write(&path, &[&container, &disc_header(b"SB4E01", true)]);
        let header = read_disc_header(&path).unwrap();
        assert_eq!(
            header,
            DiscHeader {
                id: "SB4E01".into(),
                is_wii: true,
                container: "WBFS"
            }
        );
        assert_eq!(
            check_disc_image(Some(&path)),
            Check::Good("Game found: SB4E01, North America (WBFS image)".into())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wbfs_with_bigger_sectors_follows_the_header() {
        let dir = scratch("wbfs4k");
        let path = dir.join("game.wbfs");
        let mut container = vec![0u8; 4096];
        container[..4].copy_from_slice(b"WBFS");
        container[8] = 12;
        write(&path, &[&container, &disc_header(b"SB4E01", true)]);
        assert_eq!(read_disc_header(&path).unwrap().id, "SB4E01");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn iso_header_is_read_at_byte_0() {
        let dir = scratch("iso");
        let path = dir.join("game.iso");
        write(&path, &[&disc_header(b"SB4E01", true)]);
        assert_eq!(read_disc_header(&path).unwrap().container, "ISO");
        assert!(matches!(check_disc_image(Some(&path)), Check::Good(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn other_games_and_junk_are_refused() {
        let dir = scratch("wrong");
        let other = dir.join("other.iso");
        write(&other, &[&disc_header(b"RMGE01", true)]);
        assert_eq!(
            check_disc_image(Some(&other)),
            Check::Bad("Wrong game: this disc is RMGE01, expected Super Mario Galaxy 2 (SB4E01, SB4P01, SB4J01, SB4W01)".into())
        );
        let junk = dir.join("junk.iso");
        write(&junk, &[&[0xFFu8; 0x60]]);
        assert!(matches!(check_disc_image(Some(&junk)), Check::Bad(_)));
        let tiny = dir.join("tiny.iso");
        write(&tiny, &[b"SB4"]);
        assert!(matches!(check_disc_image(Some(&tiny)), Check::Bad(_)));
        assert_eq!(
            check_disc_image(Some(&dir.join("missing.iso"))),
            Check::Bad("File not found".into())
        );
        assert_eq!(check_disc_image(None), Check::Empty);
        let odd = dir.join("odd.iso");
        write(&odd, &[&disc_header(b"SB4E01", false)]);
        assert!(matches!(check_disc_image(Some(&odd)), Check::Warn(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn key_file_must_be_sixteen_bytes() {
        let dir = scratch("key");
        let good = dir.join("key.bin");
        write(&good, &[&[7u8; 16]]);
        assert!(matches!(check_common_key(Some(&good)), Check::Good(_)));
        let bad = dir.join("long.bin");
        write(&bad, &[&[7u8; 32]]);
        assert!(matches!(check_common_key(Some(&bad)), Check::Bad(_)));
        assert!(matches!(check_common_key(Some(&dir)), Check::Bad(_)));
        assert_eq!(check_common_key(None), Check::Empty);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn make_extracted(root: &Path, id: &[u8; 6], with_dol: bool) {
        for folder in [
            "files/AudioRes",
            "files/LayoutData",
            "files/ObjectData",
            "sys",
        ] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        write(&root.join("sys/boot.bin"), &[&disc_header(id, true)]);
        if with_dol {
            write(&root.join("sys/main.dol"), &[&[0u8; 8]]);
        }
        write(&root.join("sys/bi2.bin"), &[&[0u8; 8]]);
        write(&root.join("sys/fst.bin"), &[&file_list()]);
        write(&root.join("tmd.bin"), &[&[0u8; 0x208]]);
        write(&root.join("ticket.bin"), &[&[0u8; 0x2A4]]);
        write(&root.join("files/LayoutData/b.arc"), &[b"0123456789"]);
        write(&root.join("files/LayoutData/A.arc"), &[b"x"]);
    }

    /// The disc's file list for [`make_extracted`]'s files: `LayoutData` with `A.arc` (1 byte)
    /// and `b.arc` (10 bytes).
    fn file_list() -> Vec<u8> {
        let entry = |dir: bool, name: u32, offset: u32, size: u32| {
            let mut e = (name | if dir { 1 << 24 } else { 0 }).to_be_bytes().to_vec();
            e.extend(offset.to_be_bytes());
            e.extend(size.to_be_bytes());
            e
        };
        let mut list = [entry(true, 0, 0, 4), entry(true, 0, 0, 4), entry(false, 11, 0x1000, 1), entry(false, 17, 0x2000, 10)].concat();
        list.extend(b"LayoutData\0A.arc\0b.arc\0");
        list
    }

    #[test]
    fn many_files_are_looked_at_by_several_threads_and_the_first_missing_one_is_named() {
        let dir = scratch("many-files");
        let root = dir.join("game");
        make_extracted(&root, b"SB4E01", true);
        // A list of 300 files, 10 bytes each, in the order of their names.
        let count = 300u32;
        let entry = |dir: bool, name: u32, offset: u32, size: u32| {
            let mut e = (name | if dir { 1 << 24 } else { 0 }).to_be_bytes().to_vec();
            e.extend(offset.to_be_bytes());
            e.extend(size.to_be_bytes());
            e
        };
        let mut list = [entry(true, 0, 0, count + 2), entry(true, 0, 0, count + 2)].concat();
        let mut names = b"LayoutData\0".to_vec();
        for i in 0..count {
            list.extend(entry(false, names.len() as u32, 0x1000 + i * 16, 10));
            names.extend(format!("f{i:03}.arc\0").bytes());
            write(&root.join(format!("files/LayoutData/f{i:03}.arc")), &[b"0123456789"]);
        }
        list.extend(names);
        write(&root.join("sys/fst.bin"), &[&list]);
        let game = GameDir::locate(&root).unwrap();
        assert_eq!(missing_files(&game), None);
        // Two gone, far apart: counted both, and the first in the list's order named.
        std::fs::remove_file(root.join("files/LayoutData/f250.arc")).unwrap();
        std::fs::remove_file(root.join("files/LayoutData/f007.arc")).unwrap();
        assert_eq!(
            missing_files(&game).as_deref(),
            Some("2 of the disc's 300 files are missing or cut short, such as LayoutData/f007.arc. Extract the game again.")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn extracted_folder_is_found_in_every_layout() {
        let dir = scratch("extracted");
        make_extracted(&dir.join("plain"), b"SB4E01", true);
        make_extracted(&dir.join("dolphin/DATA"), b"SB4E01", true);

        let plain = GameDir::locate(&dir.join("plain")).unwrap();
        assert_eq!(plain.game_id().as_deref(), Some("SB4E01"));
        assert!(plain.has_executable());
        assert_eq!(
            GameDir::locate(&dir.join("dolphin")).unwrap().files,
            dir.join("dolphin/DATA/files")
        );
        let inner = GameDir::locate(&dir.join("plain/files")).unwrap();
        assert_eq!(inner.sys, Some(dir.join("plain/sys")));
        assert!(GameDir::locate(&dir).is_none());

        assert_eq!(plain.files_in("LayoutData"), vec!["A.arc", "b.arc"]);
        assert_eq!(
            plain.folders_in(""),
            vec!["AudioRes", "LayoutData", "ObjectData"]
        );
        assert_eq!(plain.read("LayoutData/b.arc").unwrap(), b"0123456789");
        assert_eq!(plain.read_range("LayoutData/b.arc", 3, 4).unwrap(), b"3456");
        assert!(plain.read_range("LayoutData/b.arc", 8, 4).is_none());
        assert_eq!(plain.file_size("LayoutData/b.arc"), Some(10));

        assert!(matches!(
            check_extracted_dir(Some(&dir.join("plain"))),
            Check::Good(_)
        ));
        assert!(matches!(check_extracted_dir(Some(&dir)), Check::Bad(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn extracted_folder_problems_are_explained() {
        let dir = scratch("extracted-bad");
        make_extracted(&dir.join("other"), b"RMGE01", true);
        make_extracted(&dir.join("nodol"), b"SB4E01", false);
        assert_eq!(
            check_extracted_dir(Some(&dir.join("other"))),
            Check::Bad("Wrong game: this folder is RMGE01, expected Super Mario Galaxy 2 (SB4E01, SB4P01, SB4J01, SB4W01)".into())
        );
        assert!(matches!(
            check_extracted_dir(Some(&dir.join("nodol"))),
            Check::Warn(_)
        ));
        assert!(matches!(
            check_extracted_dir(Some(&dir.join("nope"))),
            Check::Bad(_)
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_wia_or_rvz_image_needs_no_key() {
        let dir = scratch("keyless");
        let header = disc_header(b"SB4E01", true);
        for (magic, container) in [(b"RVZ\x01", "RVZ"), (b"WIA\x01", "WIA")] {
            let mut start = vec![0u8; 0x58];
            start[..4].copy_from_slice(magic);
            let path = dir.join(format!("game.{}", container.to_lowercase()));
            write(&path, &[&start, &header]);
            let game = GameSettings { disc_image: Some(path.clone()), ..GameSettings::default() };
            let checks = GameChecks::run(&game);
            assert_eq!(checks.common_key, Check::Good(format!("No key needed for a {container} image")));
            assert!(checks.can_extract(), "{container}");
            // A key file left set from an image before, since moved, is not asked for either.
            let gone = GameSettings { disc_image: Some(path), common_key: Some(dir.join("moved.bin")), ..GameSettings::default() };
            assert!(GameChecks::run(&gone).can_extract(), "{container} with a missing key file");
        }
        // A WBFS image still asks for one.
        let mut start = vec![0u8; 512];
        start[..4].copy_from_slice(b"WBFS");
        start[8] = 9;
        let wbfs = dir.join("game.wbfs");
        write(&wbfs, &[&start, &header]);
        let checks = GameChecks::run(&GameSettings { disc_image: Some(wbfs), ..GameSettings::default() });
        assert_eq!(checks.common_key, Check::Empty);
        assert!(!checks.can_extract());
    }

    #[test]
    fn readiness_needs_a_whole_folder_and_a_disc_with_its_key_can_be_extracted() {
        let good = || Check::Good("ok".into());
        let mut checks = GameChecks {
            disc_image: Check::Empty,
            common_key: Check::Empty,
            extracted_dir: Check::Empty,
        };
        assert!(!checks.ready());
        assert_eq!(checks.summary(), "Choose your game files to play");
        checks.disc_image = good();
        assert!(!checks.ready() && !checks.can_extract());
        assert!(checks.summary().contains("key file"));
        checks.common_key = good();
        // The game reads a folder, never the image: the image is extracted first.
        assert!(!checks.ready());
        assert!(checks.can_extract());
        assert_eq!(checks.summary(), "Disc image set: choose Extract Disc on the Game Files screen");
        let folder_only = GameChecks {
            disc_image: Check::Empty,
            common_key: Check::Empty,
            extracted_dir: good(),
        };
        assert!(folder_only.ready());
        let warn = GameChecks {
            disc_image: Check::Empty,
            common_key: Check::Empty,
            extracted_dir: Check::Warn("Game data found, but sys/main.dol is missing".into()),
        };
        assert!(
            !warn.ready(),
            "data without the executable can theme the launcher but not play"
        );
    }
    #[test]
    fn a_folder_without_what_the_game_reads_first_is_not_ready() {
        let dir = scratch("starting-files");
        make_extracted(&dir.join("whole"), b"SB4E01", true);
        assert!(matches!(check_extracted_dir(Some(&dir.join("whole"))), Check::Good(_)));
        // As `sb4 extract` made it before: no title metadata or ticket beside `sys`.
        make_extracted(&dir.join("partial"), b"SB4E01", true);
        std::fs::remove_file(dir.join("partial/tmd.bin")).unwrap();
        std::fs::remove_file(dir.join("partial/ticket.bin")).unwrap();
        let check = check_extracted_dir(Some(&dir.join("partial")));
        assert_eq!(check, Check::Warn("Not a whole extraction: tmd.bin, ticket.bin missing. Extract the game again.".into()));
        assert!(check.is_usable(), "the launcher's look can still be read from it");
        let checks = GameChecks { disc_image: Check::Empty, common_key: Check::Empty, extracted_dir: check };
        assert!(!checks.ready(), "but the game cannot start from it");
        assert!(checks.summary().starts_with("Extracted folder: Not a whole extraction"), "{}", checks.summary());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_the_disc_lists_that_are_not_there_are_named() {
        let dir = scratch("missing-files");
        let root = dir.join("game");
        make_extracted(&root, b"SB4E01", true);
        let game = GameDir::locate(&root).unwrap();
        assert_eq!(missing_files(&game), None, "every file there at its size");
        std::fs::remove_file(root.join("files/LayoutData/A.arc")).unwrap();
        assert_eq!(
            missing_files(&game).as_deref(),
            Some("1 of the disc's 2 files is missing or cut short, such as LayoutData/A.arc. Extract the game again.")
        );
        // Cut short counts as well; longer does not, as the game reads it up to the list's size.
        write(&root.join("files/LayoutData/b.arc"), &[b"0123456789AB"]);
        assert!(missing_files(&game).unwrap().starts_with("1 of the disc's 2 files is missing"));
        write(&root.join("files/LayoutData/b.arc"), &[b"01234"]);
        assert!(missing_files(&game).unwrap().starts_with("2 of the disc's 2 files are missing"));
        let checks = GameChecks { disc_image: Check::Empty, common_key: Check::Empty, extracted_dir: Check::Good("ok".into()) };
        let checks = checks.with_missing_files(missing_files(&game));
        assert!(matches!(checks.extracted_dir, Check::Warn(_)) && !checks.ready());
        // A list that cannot be read is said, rather than every file passed.
        write(&root.join("sys/fst.bin"), &[&[0u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]]);
        assert!(missing_files(&game).unwrap().contains("damaged"));
        // With no list there is nothing to go by.
        std::fs::remove_file(root.join("sys/fst.bin")).unwrap();
        assert_eq!(missing_files(&game), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_disc_of_each_version_is_good_and_says_which_it_is() {
        let dir = scratch("each-disc");
        for (id, name) in [(b"SB4E01", "North America"), (b"SB4P01", "Europe"), (b"SB4J01", "Japan"), (b"SB4W01", "Asia")] {
            let path = dir.join(format!("{}.iso", String::from_utf8_lossy(id)));
            write(&path, &[&disc_header(id, true)]);
            assert_eq!(check_disc_image(Some(&path)), Check::Good(format!("Game found: {}, {name} (ISO image)", String::from_utf8_lossy(id))));
            assert_eq!(disc_image_version(&path).map(Region::name), Some(name));
            let settings = GameSettings { disc_image: Some(path), ..GameSettings::default() };
            assert_eq!(chosen_version(&settings).map(Region::name), Some(name));
        }
        // A disc of the version that has no support yet is refused with its own words, and is no version.
        let korea = dir.join("korea.iso");
        write(&korea, &[&disc_header(b"SB4K01", true)]);
        assert_eq!(check_disc_image(Some(&korea)), Check::Bad("The Korean version is not supported yet (SB4K01)".into()));
        assert_eq!(disc_image_version(&korea), None);
        let odd = dir.join("sb4x.iso");
        write(&odd, &[&disc_header(b"SB4X01", true)]);
        assert!(matches!(check_disc_image(Some(&odd)), Check::Bad(why) if why.contains("not supported")));
        let unusual = dir.join("unusual.iso");
        write(&unusual, &[&disc_header(b"SB4P01", false)]);
        assert_eq!(check_disc_image(Some(&unusual)), Check::Warn("SB4P01, Europe found, but the disc header is unusual: ISO".into()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_folder_of_each_version_is_good_and_says_which_it_is() {
        let dir = scratch("each-folder");
        for (id, name) in [(b"SB4E01", "North America"), (b"SB4P01", "Europe"), (b"SB4J01", "Japan"), (b"SB4W01", "Asia")] {
            let root = dir.join(name);
            make_extracted(&root, id, true);
            assert_eq!(check_extracted_dir(Some(&root)), Check::Good(format!("Extracted game found: {}, {name}", String::from_utf8_lossy(id))));
            let settings = GameSettings { extracted_dir: Some(root.clone()), ..GameSettings::default() };
            assert_eq!(chosen_version(&settings).map(Region::name), Some(name));
            assert_eq!(GameDir::locate(&root).unwrap().region().map(Region::name), Some(name));
        }
        make_extracted(&dir.join("korea"), b"SB4K01", true);
        assert_eq!(check_extracted_dir(Some(&dir.join("korea"))), Check::Bad("The Korean version is not supported yet (SB4K01)".into()));
        assert_eq!(chosen_version(&GameSettings { extracted_dir: Some(dir.join("korea")), ..GameSettings::default() }), None);
        // The folder is what the game reads, so it decides over a disc image of another version.
        let image = dir.join("europe.iso");
        write(&image, &[&disc_header(b"SB4P01", true)]);
        let both = GameSettings { extracted_dir: Some(dir.join("Japan")), disc_image: Some(image.clone()), ..GameSettings::default() };
        assert_eq!(chosen_version(&both), Some(Region::Japan));
        let image_only = GameSettings { disc_image: Some(image), ..GameSettings::default() };
        assert_eq!(chosen_version(&image_only), Some(Region::Europe));
        assert_eq!(chosen_version(&GameSettings::default()), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
