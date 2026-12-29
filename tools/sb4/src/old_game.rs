//! What a player of Cosmic Co-op 0.9 has already: its folder holds the game's files and the
//! player's saves, and its updater puts this program there in the place of its own
//! (`tools/old_updater_zip.py` makes the zip it takes).

use sb4_saves::{Given, Saves};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Its program's name, without the ending.
const PROGRAM: &str = "Galaxy2Coop";

/// Its folder, beside this program or in one of `places`. (It is a Windows program.)
pub(crate) fn folder(places: &[PathBuf]) -> Option<PathBuf> {
    cfg!(windows).then(|| places.iter().flat_map(|place| near(place)).find(|dir| is_one(dir))).flatten()
}

/// The folders its zip may have been unpacked to in `place`, and `place` itself.
fn near(place: &Path) -> Vec<PathBuf> {
    let unpacked = std::fs::read_dir(place).into_iter().flatten().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with(PROGRAM)).map(|entry| entry.path());
    std::iter::once(place.to_path_buf()).chain(unpacked.flat_map(|dir| [dir.join(PROGRAM), dir])).collect()
}

fn is_one(dir: &Path) -> bool {
    dir.join(format!("{PROGRAM}.exe")).is_file() && (saves_in(dir).is_dir() || game_files(dir).is_dir())
}

/// Where it keeps the game's files.
pub(crate) fn game_files(dir: &Path) -> PathBuf {
    dir.join("game_data")
}

/// Writes what the older game did not keep of the disc into the game's folder `game`: the title's
/// metadata and ticket. They have the numbers the game asks its console for, and no signature or
/// key, which nothing here looks at.
pub(crate) fn add_title_files(game: &Path) -> std::io::Result<()> {
    let boot = std::fs::read(game.join("sys").join("boot.bin"))?;
    let Some((id, maker)) = boot.get(..4).zip(boot.get(4..6)) else { return Ok(()) };
    let mut title = 0x0001_0000u32.to_be_bytes().to_vec();
    title.extend_from_slice(id);
    let mut metadata = vec![0; 0x1E4 + 36];
    metadata[0x184..0x18C].copy_from_slice(&SYSTEM.to_be_bytes());
    metadata[0x18C..0x194].copy_from_slice(&title);
    metadata[0x197] = 1; // An ordinary title.
    metadata[0x198..0x19A].copy_from_slice(maker);
    metadata[0x1DF] = 1; // One content, the game's partition.
    metadata[0x1EB] = 3;
    let mut ticket = vec![0; 0x2A4];
    ticket[0x1DC..0x1E4].copy_from_slice(&title);
    for (name, bytes) in [("tmd.bin", metadata), ("ticket.bin", ticket)] {
        let file = game.join(name);
        if !file.exists() {
            std::fs::write(file, bytes)?;
        }
    }
    Ok(())
}

/// The console's system software Super Mario Galaxy 2 asks for: IOS 56.
const SYSTEM: u64 = 0x0000_0001_0000_0038;

fn saves_in(dir: &Path) -> PathBuf {
    dir.join("saves").join("profiles")
}

/// The saves in its folder that have a game in them.
pub(crate) fn saves(dir: &Path) -> Vec<Given> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(saves_in(dir)).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext == "ini")).collect();
    found.sort();
    found.iter().filter_map(|about| read(about)).collect()
}

/// The save whose name is in the file `about`; the save itself is beside it.
fn read(about: &Path) -> Option<Given> {
    let text = std::fs::read_to_string(about).ok()?;
    let name = text.lines().find_map(|line| line.strip_prefix("name=")).unwrap_or_default().trim().to_string();
    let file = about.with_extension("bin");
    let bytes = std::fs::read(&file).ok()?;
    let begun = sb4_saves::format::files(&bytes).is_some_and(|files| files[0].is_some());
    let played = std::fs::metadata(&file).and_then(|meta| meta.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    begun.then_some(Given { name, bytes, played })
}

/// Whether the copy in `root` can take them: not once it has been played, with saves of its own.
pub(crate) fn takes_saves(root: &Path) -> bool {
    !root.join("game").join("nand").exists()
}

/// Copies its saves into the copy in `root`, and says how many. The old ones stay as they are.
pub(crate) fn bring_saves(dir: &Path, root: &Path) -> std::io::Result<usize> {
    let given = saves(dir);
    if given.is_empty() || !takes_saves(root) {
        return Ok(0);
    }
    let nand = root.join("game").join("nand");
    std::fs::create_dir_all(&nand)?;
    Saves::begin(nand.join("profiles"), &given)?;
    Ok(given.len())
}

/// The game to start, where this program stands in the old one's place and the new game is set up
/// in `root`: a player's old shortcut leads here.
pub(crate) fn game_in_its_place(program: &Path, root: Option<PathBuf>) -> Option<PathBuf> {
    program.file_stem().filter(|name| name.eq_ignore_ascii_case(PROGRAM))?;
    let root = root?;
    let starter = crate::build::starter_path(&root);
    (starter.is_file() && crate::build::game_programs(&root).program().is_file()).then_some(starter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-old-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(windows)]
    #[test]
    fn the_old_game_is_found_where_its_zip_was_unpacked() {
        let downloads = empty_folder("found");
        let places = [downloads.clone()];
        let dir = downloads.join("Galaxy2Coop-v0.9.7").join(PROGRAM);
        std::fs::create_dir_all(dir.join("game_data")).unwrap();
        // Its files without its program are not it.
        assert_eq!(folder(&places), None);
        std::fs::write(dir.join("Galaxy2Coop.exe"), "").unwrap();
        assert_eq!(folder(&places), Some(dir.clone()));
        assert_eq!(folder(&[dir.clone()]), Some(dir));
        std::fs::remove_dir_all(&downloads).unwrap();
    }

    #[test]
    fn a_game_folder_without_its_title_files_gets_them_and_others_keep_theirs() {
        let dir = empty_folder("title");
        std::fs::create_dir_all(dir.join("sys")).unwrap();
        std::fs::write(dir.join("sys").join("boot.bin"), b"SB4E01\0\0").unwrap();
        std::fs::write(dir.join("ticket.bin"), "the disc's own").unwrap();
        add_title_files(&dir).unwrap();
        let metadata = std::fs::read(dir.join("tmd.bin")).unwrap();
        assert_eq!(metadata[0x184..0x194], *b"\0\0\0\x01\0\0\0\x38\0\x01\0\0SB4E");
        assert_eq!(metadata[0x198..0x19A], *b"01");
        assert_eq!(std::fs::read(dir.join("ticket.bin")).unwrap(), b"the disc's own");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copy_that_was_played_keeps_its_own_saves() {
        let dir = empty_folder("played");
        assert!(takes_saves(&dir));
        std::fs::create_dir_all(dir.join("game").join("nand")).unwrap();
        assert!(!takes_saves(&dir));
        assert_eq!(bring_saves(&dir, &dir).unwrap(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_that_cannot_be_read_is_left_out() {
        let dir = empty_folder("unread");
        std::fs::create_dir_all(saves_in(&dir)).unwrap();
        std::fs::write(saves_in(&dir).join("save-0001.ini"), "name=Save 1\n").unwrap();
        std::fs::write(saves_in(&dir).join("save-0002.ini"), "name=Save 2\n").unwrap();
        std::fs::write(saves_in(&dir).join("save-0002.bin"), [0; 64]).unwrap();
        assert!(saves(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_program_in_the_old_ones_place_starts_the_game() {
        let root = empty_folder("place");
        assert_eq!(game_in_its_place(Path::new("Galaxy2Coop.exe"), Some(root.clone())), None, "nothing is set up yet");
        let (starter, game) = (crate::build::starter_path(&root), crate::build::game_programs(&root).program());
        for file in [&starter, &game] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        assert_eq!(game_in_its_place(Path::new("Galaxy2Coop.exe"), Some(root.clone())), Some(starter));
        assert_eq!(game_in_its_place(Path::new("Cosmic-Co-op-Setup.exe"), Some(root.clone())), None);
        assert_eq!(game_in_its_place(Path::new("Galaxy2Coop.exe"), None), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
