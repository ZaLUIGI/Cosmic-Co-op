//! The game's save as a Dolphin on this computer keeps it, to be offered as an import.

use std::fs;
use std::path::{Path, PathBuf};

/// The game's folder in a console's storage, and its save in it.
const SAVE_IN_STORAGE: [&str; 5] = ["title", "00010000", "53423445", "data", "GameData.bin"];

/// The save in the first of the places a Dolphin is usually kept that has one.
pub fn save() -> Option<PathBuf> {
    save_in(&roots())
}

/// The save in the first of these Dolphin user folders that has one.
pub fn save_in(roots: &[PathBuf]) -> Option<PathBuf> {
    roots
        .iter()
        .flat_map(|root| storages(root))
        .map(|storage| SAVE_IN_STORAGE.iter().fold(storage, |path, part| path.join(part)))
        .find(|path| path.is_file())
}

/// Where Dolphin's user folder may be.
fn roots() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut roots = Vec::new();
    if let Some(appdata) = var("APPDATA") {
        roots.push(appdata.join("Dolphin Emulator"));
    }
    if let Some(home) = var("USERPROFILE").or_else(|| var("HOME")) {
        roots.push(home.join("Documents").join("Dolphin Emulator"));
        roots.push(home.join(".local").join("share").join("dolphin-emu"));
        roots.push(home.join(".dolphin-emu"));
        roots.push(home.join("Library").join("Application Support").join("Dolphin"));
    }
    if let Some(data) = var("XDG_DATA_HOME") {
        roots.push(data.join("dolphin-emu"));
    }
    roots.retain(|root| root.is_dir());
    roots
}

/// Where a Dolphin user folder keeps its Wii storage: the folder its settings name
/// (`NANDRootPath` in `Config/Dolphin.ini`), then `Wii` in it.
fn storages(root: &Path) -> Vec<PathBuf> {
    let named = fs::read_to_string(root.join("Config").join("Dolphin.ini")).ok().and_then(|ini| {
        ini.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            (key.trim().eq_ignore_ascii_case("NANDRootPath") && !value.is_empty()).then(|| PathBuf::from(value))
        })
    });
    named.into_iter().chain(std::iter::once(root.join("Wii"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, [0u8]).unwrap();
    }

    #[test]
    fn the_save_is_found_in_the_wii_folder_or_where_the_settings_name_it() {
        let dir = std::env::temp_dir().join(format!("sb4-dolphin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (plain, moved) = (dir.join("plain"), dir.join("moved"));
        assert_eq!(save_in(&[plain.clone(), moved.clone()]), None);
        let in_storage = |storage: &Path| SAVE_IN_STORAGE.iter().fold(storage.to_path_buf(), |path, part| path.join(part));
        make(&in_storage(&plain.join("Wii")));
        assert_eq!(save_in(&[plain.clone()]), Some(in_storage(&plain.join("Wii"))));
        let elsewhere = dir.join("elsewhere");
        make(&in_storage(&elsewhere));
        fs::create_dir_all(moved.join("Config")).unwrap();
        fs::write(moved.join("Config").join("Dolphin.ini"), format!("[General]\nNANDRootPath = {}\n", elsewhere.display())).unwrap();
        assert_eq!(save_in(&[moved]), Some(in_storage(&elsewhere)));
        let _ = fs::remove_dir_all(&dir);
    }
}
