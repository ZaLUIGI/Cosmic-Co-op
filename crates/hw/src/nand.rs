//! Default contents for the host folder that stands in for the console's internal storage:
//! the system configuration file and the region settings file, generated on first run. The
//! console's language in the configuration file is set at every start, to the player's choice.

use std::fs;
use std::io;
use std::path::Path;

const SYSCONF_SIZE: usize = 0x4000;

enum Item {
    Byte(u8),
    Bool(bool),
    Long(u32),
    LongLong(u64),
    /// `len` bytes of zeros, stored with a one-byte length.
    Small(usize),
    /// `len` bytes of zeros, stored with a two-byte length.
    Big(usize),
    SmallData(&'static [u8]),
}

/// Builds a system configuration file with console settings a game can rely on.
fn build_sysconf(widescreen: bool) -> Vec<u8> {
    let nickname: &[u8] = &[0, b'P', 0, b'l', 0, b'a', 0, b'y', 0, b'e', 0, b'r', 0, 0, 0, 0, 0, 0, 0, 0, 0, 6];
    let items: Vec<(&str, Item)> = vec![
        ("IPL.CB", Item::Long(0)),
        ("IPL.AR", Item::Byte(widescreen as u8)),
        ("IPL.ARN", Item::Byte(0)),
        ("IPL.CD", Item::Bool(true)),
        ("IPL.CD2", Item::Bool(true)),
        ("IPL.DH", Item::Byte(0)),
        ("IPL.E60", Item::Byte(1)),
        ("IPL.EULA", Item::Bool(true)),
        ("IPL.FRC", Item::Long(0x28)),
        ("IPL.IDL", Item::SmallData(&[0, 1])),
        ("IPL.INC", Item::Long(8)),
        ("IPL.LNG", Item::Byte(1)), // English
        ("IPL.NIK", Item::SmallData(nickname)),
        ("IPL.PC", Item::Small(0x4A)),
        ("IPL.PGS", Item::Byte(1)), // progressive scan
        ("IPL.SSV", Item::Byte(1)),
        ("IPL.SADR", Item::Big(0x1008)),
        (SOUND, Item::Byte(SOUND_STEREO)), // as the player's choice has it at each start
        ("IPL.UPT", Item::Byte(2)),
        ("IPL.TID", Item::LongLong(0)),
        ("NET.CNF", Item::Byte(0)),
        ("NET.CTPC", Item::Long(0)),
        ("NET.PROF", Item::Byte(0)),
        ("NET.WCPC", Item::Long(0)),
        ("NET.WCFG", Item::Long(1)),
        ("DEV.BTM", Item::Byte(0)),
        ("DEV.VIM", Item::Byte(0)),
        ("DEV.CTC", Item::Byte(0)),
        ("DEV.DSM", Item::Byte(0)),
        ("BT.DINF", Item::Big(0x461)),
        ("BT.CDIF", Item::Big(0x205)),
        ("BT.SENS", Item::Long(3)),
        ("BT.SPKV", Item::Byte(0x58)),
        ("BT.MOT", Item::Byte(1)),
        ("BT.BAR", Item::Byte(1)), // sensor bar above the screen
        ("DVD.CNF", Item::Byte(0)),
        ("WWW.RST", Item::Bool(false)),
        ("MPLS.MOVIE", Item::Byte(1)),
    ];

    let mut entries: Vec<Vec<u8>> = Vec::new();
    for (name, item) in &items {
        let kind = match item {
            Item::Big(_) => 1,
            Item::Small(_) | Item::SmallData(_) => 2,
            Item::Byte(_) => 3,
            Item::Long(_) => 5,
            Item::LongLong(_) => 6,
            Item::Bool(_) => 7,
        };
        let mut e = vec![(kind << 5) | (name.len() as u8 - 1)];
        e.extend_from_slice(name.as_bytes());
        match item {
            Item::Byte(v) => e.push(*v),
            Item::Bool(v) => e.push(*v as u8),
            Item::Long(v) => e.extend(v.to_be_bytes()),
            Item::LongLong(v) => e.extend(v.to_be_bytes()),
            // Array lengths are stored as (size - 1).
            Item::Small(len) => {
                e.push(*len as u8 - 1);
                e.extend(std::iter::repeat_n(0u8, *len));
            }
            Item::SmallData(data) => {
                e.push(data.len() as u8 - 1);
                e.extend_from_slice(data);
            }
            Item::Big(len) => {
                e.extend((*len as u16 - 1).to_be_bytes());
                e.extend(std::iter::repeat_n(0u8, *len));
            }
        }
        entries.push(e);
    }

    let mut out = Vec::with_capacity(SYSCONF_SIZE);
    out.extend_from_slice(b"SCv0");
    out.extend((entries.len() as u16).to_be_bytes());
    let mut offset = out.len() + 2 * (entries.len() + 1);
    for e in &entries {
        out.extend((offset as u16).to_be_bytes());
        offset += e.len();
    }
    out.extend((offset as u16).to_be_bytes());
    for e in &entries {
        out.extend_from_slice(e);
    }
    assert!(out.len() <= SYSCONF_SIZE - 4, "system configuration does not fit");
    out.resize(SYSCONF_SIZE - 4, 0);
    out.extend_from_slice(b"SCed");
    out
}

/// What the region settings file says of a console: where it was sold, its letters, the kind of
/// picture it gives and the games it takes.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sold {
    area: &'static str,
    code: &'static str,
    video: &'static str,
    game: &'static str,
}

/// The console a title was made for, by the last of the four letters that name it (in hex, at the
/// end of its folder's name). The discs sold in Taiwan and Hong Kong are for Japan's consoles.
fn sold_for(title_dir: &str) -> Sold {
    let letter = title_dir.trim_end_matches('/').get(title_dir.trim_end_matches('/').len().saturating_sub(2)..).and_then(|hex| u8::from_str_radix(hex, 16).ok());
    match letter {
        Some(b'P') => Sold { area: "EUR", code: "LE", video: "PAL", game: "EU" },
        Some(b'J' | b'W') => Sold { area: "JPN", code: "LJ", video: "NTSC", game: "JP" },
        Some(b'K') => Sold { area: "KOR", code: "LKH", video: "NTSC", game: "KR" },
        _ => Sold { area: "USA", code: "LU", video: "NTSC", game: "US" },
    }
}

/// Scrambles the region settings file's bytes the way the console stores them, or undoes it.
fn scramble(bytes: &mut [u8]) {
    let mut key: u32 = 0x73B5_DBFA;
    for byte in bytes {
        *byte ^= key as u8;
        key = key.rotate_left(1);
    }
}

/// Builds the region settings file: `KEY=value` lines, lightly scrambled.
fn build_setting_txt(sold: Sold) -> Vec<u8> {
    let Sold { area, code, video, game } = sold;
    let text = format!("AREA={area}\r\nMODEL=RVL-001({area})\r\nDVD=0\r\nMPCH=0x7FFE\r\nCODE={code}\r\nSERNO=100000000\r\nVIDEO={video}\r\nGAME={game}\r\n");
    let mut out = text.into_bytes();
    out.resize(0x100, 0);
    scramble(&mut out);
    out
}

/// Whether a region settings file is whole and of a console that takes the same games.
fn is_setting_txt(bytes: &[u8], sold: Sold) -> bool {
    let mut text = bytes.to_vec();
    scramble(&mut text);
    let says = |line: String| text.windows(line.len()).any(|there| there == line.as_bytes());
    bytes.len() == 0x100 && says(format!("AREA={}\r\n", sold.area)) && says(format!("GAME={}\r\n", sold.game))
}

/// The console's language setting in the system configuration: a number (0 Japanese, 1 English,
/// 2 German, 3 French, 4 Spanish, ...), which the game asks for once, at its start, to pick its language.
const LANGUAGE: &str = "IPL.LNG";

/// Where the one-byte item `name` has its value in a system configuration file, if the file
/// is one and has it.
fn byte_item(data: &[u8], name: &str) -> Option<usize> {
    if data.get(..4)? != b"SCv0" {
        return None;
    }
    let count = u16::from_be_bytes([*data.get(4)?, *data.get(5)?]) as usize;
    (0..count).find_map(|i| {
        let at = u16::from_be_bytes([*data.get(6 + 2 * i)?, *data.get(7 + 2 * i)?]) as usize;
        let head = *data.get(at)?;
        let len = (head & 0x1F) as usize + 1;
        // Kind 3 is a byte.
        (head >> 5 == 3 && data.get(at + 1..at + 1 + len)? == name.as_bytes() && at + 1 + len < data.len()).then_some(at + 1 + len)
    })
}

/// The console's sound setting: 0 mono, 1 stereo, 2 surround (Dolby Pro Logic II). With
/// surround, the game mixes each sound by where it is around the player, behind too.
const SOUND: &str = "IPL.SND";
pub const SOUND_STEREO: u8 = 1;
pub const SOUND_SURROUND: u8 = 2;

/// Sets the console's language in the system configuration file under `root` to the console's
/// number for it, if it is not that already. Returns the number it was before, when it changed.
pub fn set_language(root: &Path, language: u8) -> io::Result<Option<u8>> {
    set_byte(root, LANGUAGE, "language", language)
}

/// Sets the console's sound setting ([`SOUND_STEREO`] or [`SOUND_SURROUND`]) the same way.
pub fn set_sound(root: &Path, sound: u8) -> io::Result<Option<u8>> {
    set_byte(root, SOUND, "sound", sound)
}

/// Sets the one-byte item `name` (the `what` setting) in the system configuration file under
/// `root`, if it is not `value` already. Returns the value it was before, when it changed.
fn set_byte(root: &Path, name: &str, what: &str, value: u8) -> io::Result<Option<u8>> {
    let path = root.join("shared2/sys/SYSCONF");
    let mut data = fs::read(&path)?;
    let Some(at) = byte_item(&data, name) else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("the system configuration file has no {what} setting")));
    };
    let before = data[at];
    if before == value {
        return Ok(None);
    }
    data[at] = value;
    // Whole or not at all: beside, then renamed over.
    let beside = path.with_extension("new");
    fs::write(&beside, &data)?;
    if let Err(e) = fs::rename(&beside, &path) {
        let _ = fs::remove_file(&beside);
        return Err(e);
    }
    Ok(Some(before))
}

/// Creates the folders and system files a game expects, leaving anything that exists alone.
pub fn prepare(root: &Path, title_dir: &str) -> io::Result<()> {
    for dir in ["tmp", "shared2/sys", "shared2/wc24", "shared1", "sys", "meta", "import", "ticket", "title/00000001/00000002/data"] {
        fs::create_dir_all(root.join(dir))?;
    }
    fs::create_dir_all(root.join(title_dir).join("data"))?;
    fs::create_dir_all(root.join(title_dir).join("content"))?;
    // Each whole or not at all: one left cut off (the disk was full, the game was ended just
    // then) would be read as it is ever after, so it is made anew.
    let make = |path: &str, whole: &dyn Fn(&[u8]) -> bool, bytes: &dyn Fn() -> Vec<u8>| -> io::Result<()> {
        let path = root.join(path);
        if fs::read(&path).is_ok_and(|there| whole(&there)) {
            return Ok(());
        }
        let part = path.with_extension("part");
        fs::write(&part, bytes()).and_then(|()| fs::rename(&part, &path))
    };
    make("shared2/sys/SYSCONF", &|b| b.len() == SYSCONF_SIZE && b.starts_with(b"SCv0") && b.ends_with(b"SCed"), &|| build_sysconf(true))?;
    // (Made again when the game played next is another region's.)
    let sold = sold_for(title_dir);
    make("title/00000001/00000002/data/setting.txt", &|b| is_setting_txt(b, sold), &|| build_setting_txt(sold))?;
    stand_in_banner(&root.join(title_dir).join("data"))
}

/// The size of the picture file the game keeps beside its save.
const BANNER_SIZE: usize = 0x72A0;

/// A save copied in by hand (`GameData.bin` from a Dolphin folder, say) has no picture file beside
/// it, and the game calls such a save corrupt and offers to delete it. A plain picture file of
/// the size the game checks stands in for the real one, which the game writes at its next save.
/// A folder with no save in it, or a picture file already there, is left alone.
pub(crate) fn stand_in_banner(data: &Path) -> io::Result<()> {
    let (save, banner) = (data.join("GameData.bin"), data.join("banner.bin"));
    if !save.is_file() || banner.exists() {
        return Ok(());
    }
    let mut bytes = b"WIBN".to_vec();
    bytes.resize(BANNER_SIZE, 0);
    let part = banner.with_extension("part");
    fs::write(&part, bytes).and_then(|()| fs::rename(&part, &banner))?;
    eprintln!("[save] {} has no banner.bin beside it, which the game takes for a corrupt save: a plain one is put there", save.display());
    Ok(())
}

/// The file that holds the storage (see [`take`]).
static TAKEN: std::sync::Mutex<Option<fs::File>> = std::sync::Mutex::new(None);

/// Lets go of the storage, for a game that is started again at once and whose save is whole: the
/// next one would otherwise wait for the system to be done with this process.
pub fn release() {
    *TAKEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Takes the storage for this game alone, until the program ends: two games at once would write
/// the same save over each other. The file it is taken by stays, and means nothing by itself.
pub fn take(root: &Path) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    for tries in 0.. {
        match options.open(root.join(".in-use")) {
            #[cfg(unix)]
            Ok(file) => match file.try_lock() {
                // Another game has the lock, or one that is just ending.
                Err(fs::TryLockError::WouldBlock) => {
                    if tries >= 8 {
                        return Err(io::Error::new(io::ErrorKind::ResourceBusy, "the game is already running, and two at once would write over each other's save"));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                // A storage that cannot be locked says so when the game saves.
                result => {
                    if result.is_ok() {
                        *TAKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
                    }
                    break;
                }
            },
            #[cfg(not(unix))]
            Ok(file) => {
                *TAKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
                break;
            }
            // ERROR_SHARING_VIOLATION: another game has it, or a virus scanner for a moment, or a
            // game that is just ending.
            #[cfg(not(unix))]
            Err(e) if e.raw_os_error() == Some(32) => {
                if tries >= 8 {
                    return Err(io::Error::new(io::ErrorKind::ResourceBusy, "the game is already running, and two at once would write over each other's save"));
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            // A storage that cannot be written to says so when the game saves.
            #[cfg(not(target_os = "android"))]
            Err(_) => break,
            // (Said here too: a file copied in over adb belongs to another user, and the game
            // then runs without holding the storage.)
            #[cfg(target_os = "android")]
            Err(e) => {
                eprintln!("[save] {} could not be opened ({e}): the storage is not held for this game alone", root.join(".in-use").display());
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysconf_layout() {
        let data = build_sysconf(true);
        assert_eq!(data.len(), SYSCONF_SIZE);
        assert_eq!(&data[..4], b"SCv0");
        assert_eq!(&data[SYSCONF_SIZE - 4..], b"SCed");
        let count = u16::from_be_bytes([data[4], data[5]]) as usize;
        let offset = |i: usize| u16::from_be_bytes([data[6 + 2 * i], data[7 + 2 * i]]) as usize;
        // First entry: IPL.CB, a 4-byte value.
        let first = offset(0);
        assert_eq!(data[first], (5 << 5) | 5);
        assert_eq!(&data[first + 1..first + 7], b"IPL.CB");
        assert_eq!(offset(1) - first, 1 + 6 + 4);
        // Second entry: aspect ratio byte set to widescreen.
        let second = offset(1);
        assert_eq!(&data[second + 1..second + 7], b"IPL.AR");
        assert_eq!(data[second + 7], 1);
        assert!(offset(count) < SYSCONF_SIZE - 4);
    }

    #[test]
    fn a_storage_let_go_of_is_taken_at_once_by_the_next_game() {
        let root = std::env::temp_dir().join(format!("sb4-nand-let-go-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        take(&root).unwrap();
        release();
        // The next game does not wait for this process to end, as it did while it was held.
        let began = std::time::Instant::now();
        take(&root).unwrap();
        assert!(began.elapsed() < std::time::Duration::from_millis(200));
        release();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn system_files_cut_off_are_made_anew_and_whole_ones_left_alone() {
        let root = std::env::temp_dir().join(format!("sb4-nand-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        prepare(&root, "title/a").unwrap();
        let (sysconf, setting) = (root.join("shared2/sys/SYSCONF"), root.join("title/00000001/00000002/data/setting.txt"));
        let (whole, txt) = (fs::read(&sysconf).unwrap(), fs::read(&setting).unwrap());
        // Changed by the game, but whole: kept.
        let mut mine = whole.clone();
        mine[100] ^= 1;
        fs::write(&sysconf, &mine).unwrap();
        prepare(&root, "title/a").unwrap();
        assert_eq!(fs::read(&sysconf).unwrap(), mine);
        // Cut off, and filled with zeros.
        fs::write(&sysconf, &whole[..1000]).unwrap();
        fs::write(&setting, [0u8; 0x100]).unwrap();
        prepare(&root, "title/a").unwrap();
        assert!(fs::read(&sysconf).unwrap() == whole && fs::read(&setting).unwrap() == txt);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_save_copied_in_by_hand_gets_the_picture_file_the_game_wants() {
        let root = std::env::temp_dir().join(format!("sb4-hw-nand-banner-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let title = "title/00010000/53423445";
        let data = root.join(title).join("data");
        // No save: no picture file either.
        prepare(&root, title).unwrap();
        assert!(!data.join("banner.bin").exists());
        // A save with none beside it.
        fs::write(data.join("GameData.bin"), [1u8; 12448]).unwrap();
        prepare(&root, title).unwrap();
        let banner = fs::read(data.join("banner.bin")).unwrap();
        assert_eq!((banner.len(), &banner[..4]), (0x72A0, &b"WIBN"[..]));
        assert!(!data.join("banner.part").exists());
        // The game's own, written at a save, is never put over.
        fs::write(data.join("banner.bin"), b"the game's").unwrap();
        prepare(&root, title).unwrap();
        assert_eq!(fs::read(data.join("banner.bin")).unwrap(), b"the game's");
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn only_one_game_at_a_time_has_the_storage() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::env::temp_dir().join(format!("sb4-nand-taken-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        // As another game holds it.
        let other = fs::OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(root.join(".in-use")).unwrap();
        assert!(take(&root).unwrap_err().to_string().contains("already running"));
        // It has ended: the file it left does not keep the next one out.
        drop(other);
        take(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn only_one_game_at_a_time_has_the_storage() {
        let root = std::env::temp_dir().join(format!("sb4-nand-taken-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        // As another game holds it.
        let other = fs::OpenOptions::new().write(true).create(true).truncate(false).open(root.join(".in-use")).unwrap();
        other.lock().unwrap();
        assert!(take(&root).unwrap_err().to_string().contains("already running"));
        // It has ended: the file it left does not keep the next one out.
        drop(other);
        take(&root).unwrap();
    }

    #[test]
    fn the_language_is_set_in_a_file_that_exists_and_the_rest_is_left_as_it_is() {
        let root = std::env::temp_dir().join(format!("sb4-hw-nand-language-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        prepare(&root, "title/00010000/53423445").unwrap();
        let path = root.join("shared2/sys/SYSCONF");
        let made = fs::read(&path).unwrap();
        let at = byte_item(&made, LANGUAGE).unwrap();
        assert_eq!(made[at], 1, "made in English");
        assert_eq!(&made[at - 7..at], b"IPL.LNG");
        // English already: nothing is written.
        assert_eq!(set_language(&root, 1).unwrap(), None);
        // French: one byte changes.
        assert_eq!(set_language(&root, 3).unwrap(), Some(1));
        let french = fs::read(&path).unwrap();
        assert_eq!(french[at], 3);
        let differing: Vec<usize> = (0..made.len()).filter(|&i| made[i] != french[i]).collect();
        assert_eq!(differing, [at]);
        assert_eq!(set_language(&root, 3).unwrap(), None);
        assert_eq!(set_language(&root, 4).unwrap(), Some(3));
        assert!(!path.with_extension("new").exists());
        // Other one-byte items are found by their own names, and a longer name is not taken
        // for a shorter one.
        assert_eq!(made[byte_item(&made, "IPL.AR").unwrap()], 1);
        assert_eq!(made[byte_item(&made, "IPL.ARN").unwrap()], 0);
        assert_eq!(byte_item(&made, "IPL.NOPE"), None);
        assert_eq!(byte_item(&made, "IPL.CB"), None, "not a byte");
        // A file that is not a system configuration is left alone, and said to be none.
        fs::write(&path, b"not a configuration").unwrap();
        assert!(set_language(&root, 1).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"not a configuration");
        assert_eq!(byte_item(b"SCv0\x00\x09", LANGUAGE), None, "cut short");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_sound_setting_is_made_stereo_and_set_to_surround_and_back() {
        let root = std::env::temp_dir().join(format!("sb4-hw-nand-sound-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        prepare(&root, "title/00010000/53423445").unwrap();
        let path = root.join("shared2/sys/SYSCONF");
        let made = fs::read(&path).unwrap();
        let at = byte_item(&made, SOUND).unwrap();
        assert_eq!(made[at], SOUND_STEREO);
        assert_eq!(set_sound(&root, SOUND_STEREO).unwrap(), None);
        assert_eq!(set_sound(&root, SOUND_SURROUND).unwrap(), Some(SOUND_STEREO));
        let surround = fs::read(&path).unwrap();
        let differing: Vec<usize> = (0..made.len()).filter(|&i| made[i] != surround[i]).collect();
        assert_eq!(differing, [at]);
        assert_eq!(set_sound(&root, SOUND_STEREO).unwrap(), Some(SOUND_SURROUND));
        assert_eq!(fs::read(&path).unwrap(), made);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn setting_txt_is_of_the_console_the_game_was_made_for() {
        for (folder, area, video) in [("title/00010000/53423445", "USA", "NTSC"), ("title/00010000/53423450", "EUR", "PAL"), ("title/00010000/5342344a", "JPN", "NTSC"), ("title/00010000/53423457", "JPN", "NTSC")] {
            let sold = sold_for(folder);
            let mut data = build_setting_txt(sold);
            assert_eq!(data.len(), 0x100);
            assert!(is_setting_txt(&data, sold));
            scramble(&mut data);
            assert!(data.starts_with(format!("AREA={area}\r\n").as_bytes()));
            assert!(String::from_utf8_lossy(&data).contains(&format!("VIDEO={video}\r\n")));
        }
        let (usa, europe) = (sold_for("title/00010000/53423445"), sold_for("title/00010000/53423450"));
        assert!(!is_setting_txt(&build_setting_txt(usa), europe), "made again for a game of another region");
        assert!(!is_setting_txt(&[0; 0x100], usa) && !is_setting_txt(&build_setting_txt(usa)[..0x80], usa));
    }
}
