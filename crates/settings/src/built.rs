//! Which of the game's versions a built game is of.
//!
//! One build is of one version: the game's program holds the code made from that version's disc.
//! The program carries a mark that says which, so that the launcher can tell before it starts it
//! with game files of another. `sb4 build` keeps a copy of the program for each version it was
//! built for, so that going back to one built from the same sources needs no new build.

use crate::Region;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const MARK: &[u8; 18] = b"FaceShip built for";
/// The mark's length: its words, a space, the game ID and a full stop.
pub const MARK_LEN: usize = MARK.len() + 8;

/// The mark of a program made from the version with `game_id`.
pub const fn mark(game_id: &str) -> [u8; MARK_LEN] {
    let id = game_id.as_bytes();
    assert!(id.len() == 6);
    let mut out = [b' '; MARK_LEN];
    let mut i = 0;
    while i < MARK.len() {
        out[i] = MARK[i];
        i += 1;
    }
    let mut i = 0;
    while i < id.len() {
        out[MARK.len() + 1 + i] = id[i];
        i += 1;
    }
    out[MARK_LEN - 1] = b'.';
    out
}

/// The version the game's program `program` was built for: `None` where it cannot be read. One
/// with no mark was built when there was only North America's.
pub fn built_for(program: &Path) -> Option<Region> {
    let mut file = std::fs::File::open(program).ok()?;
    const PART: usize = 4 << 20;
    let mut bytes = vec![0; PART];
    // The end of the part before, which a mark may begin in.
    let mut held = 0;
    loop {
        let read = file.read(&mut bytes[held..]).ok()?;
        if read == 0 {
            return Some(Region::NorthAmerica);
        }
        let end = held + read;
        if let Some(region) = marked(&bytes[..end]) {
            return Some(region);
        }
        held = end.min(MARK_LEN - 1);
        bytes.copy_within(end - held..end, 0);
    }
}

/// The version a mark in `bytes` names. (The words of it alone, as this file's own have them,
/// are no mark.)
fn marked(bytes: &[u8]) -> Option<Region> {
    let mut from = 0;
    while let Some(at) = bytes.get(from..)?.iter().position(|&b| b == MARK[0]).map(|i| from + i) {
        let mark_here = bytes.get(at..at + MARK_LEN).filter(|m| m.starts_with(MARK) && m[MARK.len()] == b' ' && m[MARK_LEN - 1] == b'.');
        if let Some(region) = mark_here.and_then(|m| Region::from_game_id(std::str::from_utf8(&m[MARK.len() + 1..MARK_LEN - 1]).ok()?)) {
            return Some(region);
        }
        from = at + 1;
    }
    None
}

/// The folder a build puts the game's program in, and the copies of it kept beside for each
/// version.
#[derive(Clone, Debug)]
pub struct Programs {
    folder: PathBuf,
}

/// What a kept program, and the one in place, were built from: `sb4 build`'s own sum of the
/// sources, whatever the version.
const SOURCES: &str = "sources.txt";

impl Programs {
    /// Those in `folder`, where the game's program is (`game/target/release` of a checkout).
    pub fn in_folder(folder: impl Into<PathBuf>) -> Self {
        Self { folder: folder.into() }
    }

    /// The game's program, which the launcher starts.
    pub fn program(&self) -> PathBuf {
        self.folder.join(format!("sb4-game{}", std::env::consts::EXE_SUFFIX))
    }

    fn kept_folder(&self, region: Region) -> PathBuf {
        self.folder.join("versions").join(region.game_id())
    }

    /// The program kept for `region`.
    pub fn kept(&self, region: Region) -> PathBuf {
        self.kept_folder(region).join(self.program().file_name().unwrap_or_default())
    }

    /// What the program in place was built from, where `sb4 build` finished it.
    pub fn sources(&self) -> Option<String> {
        read_sources(&self.folder)
    }

    /// Whether there is a program for `region` kept from the same sources as `sources`.
    pub fn has(&self, region: Region, sources: &str) -> bool {
        !sources.is_empty() && self.kept(region).is_file() && read_sources(&self.kept_folder(region)).as_deref() == Some(sources)
    }

    /// Whether `region`'s program can be put in place at once, as it was built with the one
    /// there now.
    pub fn can_change_to(&self, region: Region) -> bool {
        self.sources().is_some_and(|sources| self.has(region, &sources))
    }

    /// A build is about to write the program: until [`Self::keep`], nothing says what is there.
    pub fn begin(&self) {
        let _ = std::fs::remove_file(self.folder.join(SOURCES));
    }

    /// `program` was put in place by something else than a build: what the note beside it says of
    /// the sources is not of it.
    pub fn forget(program: &Path) {
        let _ = std::fs::remove_file(program.with_file_name(SOURCES));
    }

    /// The program in place was built for `region` from `sources`: a copy of it is kept, and
    /// those of other sources are taken away.
    pub fn keep(&self, region: Region, sources: &str) -> io::Result<()> {
        for other in Region::ALL {
            if other == region || !self.has(other, sources) {
                remove_kept(&self.kept_folder(other), &self.kept(other))?;
            }
        }
        let folder = self.kept_folder(region);
        std::fs::create_dir_all(&folder)?;
        std::fs::copy(self.program(), self.kept(region))?;
        std::fs::write(folder.join(SOURCES), sources)?;
        std::fs::write(self.folder.join(SOURCES), sources)
    }

    /// Puts the program kept for `region` in place of the one there. The old one is first
    /// moved aside, and comes back if the new one cannot be written. (Not written over: it may
    /// be the same file as the one in Cargo's own folder.)
    pub fn bring_back(&self, region: Region) -> io::Result<()> {
        let (program, kept) = (self.program(), self.kept(region));
        let sources = read_sources(&self.kept_folder(region)).ok_or(io::ErrorKind::NotFound)?;
        let (new, old) = (program.with_extension("new"), program.with_extension("old-version"));
        std::fs::copy(&kept, &new)?;
        let _ = std::fs::remove_file(&old);
        let there = program.exists();
        if there {
            std::fs::rename(&program, &old).inspect_err(|_| drop(std::fs::remove_file(&new)))?;
        }
        if let Err(e) = std::fs::rename(&new, &program) {
            if there {
                let _ = std::fs::rename(&old, &program);
            }
            let _ = std::fs::remove_file(&new);
            return Err(e);
        }
        let _ = std::fs::remove_file(&old);
        std::fs::write(self.folder.join(SOURCES), sources)
    }
}

fn read_sources(folder: &Path) -> Option<String> {
    std::fs::read_to_string(folder.join(SOURCES)).ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
}

/// Takes away one kept program: its two files and its folder, nothing else.
fn remove_kept(folder: &Path, program: &Path) -> io::Result<()> {
    for file in [folder.join(SOURCES), program.to_path_buf()] {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    let _ = std::fs::remove_dir(folder);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("faceship-built-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_programs_mark_says_which_version_it_is_of_wherever_it_stands() {
        let dir = folder("mark");
        let file = dir.join("game");
        for region in Region::ALL {
            let mark = mark(region.game_id());
            for before in [0, 5, (4 << 20) - 10, (4 << 20) - MARK_LEN, (8 << 20) + 3] {
                // The words alone, and a version that is not known, are passed over.
                let mut bytes = vec![b'F'; before];
                bytes.extend(b"FaceShip built for SB4K01.FaceShip built for ");
                bytes.extend(mark);
                bytes.extend([0; 40]);
                std::fs::write(&file, &bytes).unwrap();
                assert_eq!(built_for(&file), Some(region), "{before} bytes before it");
            }
        }
        std::fs::write(&file, b"a program of 1.0.0: FaceShip built for nobody").unwrap();
        assert_eq!(built_for(&file), Some(Region::NorthAmerica), "there was one version before the mark");
        assert_eq!(built_for(&dir.join("none")), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_version_built_before_comes_back_only_when_it_is_of_the_same_sources() {
        let dir = folder("kept");
        let programs = Programs::in_folder(&dir);
        let build = |region: Region, sources: &str, text: &str| {
            programs.begin();
            assert_eq!(programs.sources(), None);
            std::fs::write(programs.program(), text).unwrap();
            programs.keep(region, sources).unwrap();
        };
        let there = || std::fs::read_to_string(programs.program()).unwrap();
        assert!(!programs.can_change_to(Region::Europe));
        build(Region::NorthAmerica, "one", "america 1");
        build(Region::Europe, "one", "europe 1");
        assert!(programs.can_change_to(Region::NorthAmerica) && programs.can_change_to(Region::Europe) && !programs.can_change_to(Region::Japan));
        programs.bring_back(Region::NorthAmerica).unwrap();
        assert_eq!((there().as_str(), programs.sources().as_deref()), ("america 1", Some("one")));
        programs.bring_back(Region::Europe).unwrap();
        assert_eq!(there(), "europe 1");
        // Newer sources: what was built from the old ones goes, and is not offered.
        std::fs::write(programs.kept_folder(Region::NorthAmerica).join("mine.txt"), "the player's own").unwrap();
        build(Region::Europe, "two", "europe 2");
        assert!(!programs.can_change_to(Region::NorthAmerica) && !programs.kept(Region::NorthAmerica).exists());
        assert!(programs.kept_folder(Region::NorthAmerica).join("mine.txt").is_file(), "only what was put there is taken away");
        assert!(programs.bring_back(Region::NorthAmerica).is_err());
        assert_eq!(there(), "europe 2", "a change that cannot be made leaves the program as it was");
        // A build that stopped half way: nothing is known of what is there.
        programs.begin();
        assert!(!programs.can_change_to(Region::Europe));
        assert!(programs.has(Region::Europe, "two") && !programs.has(Region::Europe, ""));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
