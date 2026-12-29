//! The disc's files the mods turned on replace, for what reads the game's files outside the
//! game itself (its texts, the window's title bar, the headset's room, `--stage`): the game
//! reads them through the disc drive, which already knows, and these readers ask here, so
//! that both see the same file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

struct Replaced {
    /// The disc's `files` folder.
    files: PathBuf,
    /// For a path in the disc's file tree (`StageData/X/XMap.arc`), the file read in its place.
    by_disc: HashMap<String, PathBuf>,
}

static REPLACED: OnceLock<Replaced> = OnceLock::new();

/// Says which of the files under `files` are read from elsewhere; once, before the game starts.
/// `false` if it was said already.
pub fn set_replaced(files: PathBuf, by_disc: HashMap<String, PathBuf>) -> bool {
    REPLACED.set(Replaced { files, by_disc }).is_ok()
}

/// `path`, a file under the disc's `files` folder, or the mod's file read in its place.
pub fn replaced(path: PathBuf) -> PathBuf {
    let Some(replaced) = REPLACED.get() else { return path };
    let Ok(rel) = path.strip_prefix(&replaced.files) else { return path };
    let rel: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    replaced.by_disc.get(&rel.join("/")).cloned().unwrap_or(path)
}

/// [`replaced`] for `rel` (`/`-separated) in `files`.
pub fn replaced_in(files: &Path, rel: &str) -> PathBuf {
    let mut path = files.to_path_buf();
    path.extend(rel.split('/').filter(|s| !s.is_empty()));
    replaced(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_file_is_read_from_the_mod_and_the_rest_from_the_disc() {
        let files = PathBuf::from("/game/files");
        let by_disc = HashMap::from([("StageData/Sky/SkyMap.arc".to_string(), PathBuf::from("/mods/m/SkyMap.arc"))]);
        assert!(set_replaced(files.clone(), by_disc));
        assert_eq!(replaced_in(&files, "StageData/Sky/SkyMap.arc"), PathBuf::from("/mods/m/SkyMap.arc"));
        assert_eq!(replaced(files.join("StageData").join("Sky").join("SkyMap.arc")), PathBuf::from("/mods/m/SkyMap.arc"));
        assert_eq!(replaced_in(&files, "ObjectData/X.arc"), files.join("ObjectData/X.arc"));
        assert_eq!(replaced(PathBuf::from("/other/StageData/Sky/SkyMap.arc")), PathBuf::from("/other/StageData/Sky/SkyMap.arc"));
        assert!(!set_replaced(files, HashMap::new()));
    }
}
