//! The player's saves: as many as wanted, each a folder with the save as the game writes it (the
//! game in its file 1) and the name the player gave it. The folder of the save played last is
//! named in `last.txt`; removed saves are kept in `removed`.

pub mod dolphin;
pub mod format;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

use format::{GameFile, GreenStars};

const SAVE_FILE: &str = "GameData.bin";
const NAME_FILE: &str = "name.txt";
/// An empty file in a save's folder: its new game starts on Starship Mario.
const SHIP_FILE: &str = "skip-prologue";
const LAST_FILE: &str = "last.txt";
const REMOVED: &str = "removed";
pub const NAME_LENGTH: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// Its folder's name.
    pub id: String,
    pub name: String,
    /// `None` until the game has been begun.
    pub game: Option<GameFile>,
    /// Its new game starts on Starship Mario, not with the prologue. Only until its first star.
    pub skip_prologue: bool,
}

/// A save from elsewhere, with the game in its file 1.
pub struct Given {
    pub name: String,
    pub bytes: Vec<u8>,
    pub played: SystemTime,
}

pub struct Saves {
    dir: PathBuf,
    green: OnceLock<GreenStars>,
}

impl Saves {
    /// The saves in `dir`. The first time, each begun file of the save in `earlier` becomes one,
    /// and that save stays as it is.
    pub fn open(dir: PathBuf, earlier: &Path) -> io::Result<Saves> {
        if !dir.exists() {
            // Beside first, so that one left half done is begun anew.
            let part = dir.with_extension("part");
            if part.exists() {
                fs::remove_dir_all(&part)?;
            }
            fs::create_dir_all(&part)?;
            Saves::at(part.clone()).bring_in(earlier)?;
            fs::rename(&part, &dir)?;
        }
        let saves = Saves::at(dir);
        if saves.list().is_empty() {
            saves.create("")?;
        }
        Ok(saves)
    }

    /// Makes `dir`, which is not there yet, with the saves `given` in it.
    pub fn begin(dir: PathBuf, given: &[Given]) -> io::Result<Saves> {
        let part = dir.with_extension("part");
        if part.exists() {
            fs::remove_dir_all(&part)?;
        }
        fs::create_dir_all(&part)?;
        let saves = Saves::at(part.clone());
        for save in given {
            let file = saves.folder(&saves.create(&save.name)?).join(SAVE_FILE);
            write_whole(&file, &save.bytes)?;
            fs::File::options().write(true).open(&file)?.set_modified(save.played)?;
        }
        fs::rename(&part, &dir)?;
        Ok(Saves::at(dir))
    }

    fn at(dir: PathBuf) -> Saves {
        Saves { dir, green: OnceLock::new() }
    }

    /// Tells which stars are Green Stars, as the disc has them. Only the first call counts.
    pub fn set_green(&self, green: GreenStars) {
        let _ = self.green.set(green);
    }

    fn bring_in(&self, earlier: &Path) -> io::Result<()> {
        let bytes = match fs::read(earlier.join(SAVE_FILE)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            read => read?,
        };
        let begun = format::files(&bytes).unwrap_or_default();
        for n in (0..begun.len()).filter(|&n| begun[n].is_some()) {
            if let Some(one) = format::only_file(&bytes, n) {
                write_whole(&self.folder(&self.create("")?).join(SAVE_FILE), &one)?;
            }
        }
        Ok(())
    }

    pub fn folder(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    /// All of them, the one played last first.
    pub fn list(&self) -> Vec<Profile> {
        let mut found: Vec<(SystemTime, Profile)> = self.ids().filter_map(|id| Some((self.played(&id), self.get(&id)?))).collect();
        found.sort_by(|(a, first), (b, second)| b.cmp(a).then(first.id.cmp(&second.id)));
        found.into_iter().map(|(_, profile)| profile).collect()
    }

    pub fn get(&self, id: &str) -> Option<Profile> {
        let name = fs::read_to_string(self.folder(id).join(NAME_FILE)).ok()?;
        let nobody = GreenStars::default();
        let green = self.green.get().unwrap_or(&nobody);
        let game = fs::read(self.folder(id).join(SAVE_FILE)).ok().and_then(|bytes| format::files_with(&bytes, green)?[0]);
        // Without a star the game would start the prologue again.
        let skip_prologue = game.is_none_or(|game| game.stars == 0) && self.folder(id).join(SHIP_FILE).exists();
        Some(Profile { id: id.to_string(), name, game, skip_prologue })
    }

    fn ids(&self) -> impl Iterator<Item = String> {
        fs::read_dir(&self.dir).into_iter().flatten().flatten().filter_map(|entry| entry.file_name().into_string().ok())
    }

    fn played(&self, id: &str) -> SystemTime {
        let written = |file| fs::metadata(self.folder(id).join(file)).and_then(|about| about.modified()).ok();
        written(SAVE_FILE).or_else(|| written(NAME_FILE)).unwrap_or(SystemTime::UNIX_EPOCH)
    }

    /// The one chosen last, or else the one played last.
    pub fn last(&self) -> Option<Profile> {
        let id = fs::read_to_string(self.dir.join(LAST_FILE)).unwrap_or_default();
        self.get(id.trim()).filter(|_| !id.trim().is_empty()).or_else(|| self.list().into_iter().next())
    }

    pub fn set_last(&self, id: &str) -> io::Result<()> {
        write_whole(&self.dir.join(LAST_FILE), id.as_bytes())
    }

    /// The name a new save gets when the player gives it none.
    pub fn next_name(&self) -> String {
        let names: Vec<String> = self.list().into_iter().map(|profile| profile.name).collect();
        (1..).map(|n| format!("Save {n}")).find(|name| !names.contains(name)).unwrap_or_default()
    }

    /// A save with no game in it yet. Returns its id.
    pub fn create(&self, name: &str) -> io::Result<String> {
        self.create_with(name, false)
    }

    /// [`Saves::create`], whose game starts on Starship Mario if `skip_prologue`.
    pub fn create_with(&self, name: &str, skip_prologue: bool) -> io::Result<String> {
        let name = Some(clean(name)).filter(|name| !name.is_empty()).unwrap_or_else(|| self.next_name());
        let id = (1..).map(|n| format!("save-{n:03}")).find(|id| !self.folder(id).exists()).unwrap_or_default();
        fs::create_dir(self.folder(&id))?;
        write_whole(&self.folder(&id).join(NAME_FILE), name.as_bytes())?;
        if skip_prologue {
            fs::write(self.folder(&id).join(SHIP_FILE), [])?;
        }
        Ok(id)
    }

    /// Makes a save of each game file in the save `bytes`, named `<prefix> <file number>`.
    /// Returns their ids, or why `bytes` is no save the game takes.
    pub fn import(&self, bytes: &[u8], prefix: &str) -> Result<Vec<String>, String> {
        if let Some(why) = format::why_not_a_save(bytes) {
            return Err(format!("not a Super Mario Galaxy 2 save ({why})"));
        }
        let begun = format::files(bytes).unwrap_or_default();
        let mut ids = Vec::new();
        for n in (0..format::FILE_COUNT).filter(|&n| begun[n].is_some()) {
            let Some(one) = format::only_file(bytes, n) else { continue };
            let made = self.create(&format!("{prefix} {}", n + 1)).and_then(|id| write_whole(&self.folder(&id).join(SAVE_FILE), &one).map(|()| id));
            ids.push(made.map_err(|e| e.to_string())?);
        }
        if ids.is_empty() {
            return Err("the save has no game files".into());
        }
        Ok(ids)
    }

    /// [`Saves::import`] for the save in the file `path`.
    pub fn import_file(&self, path: &Path, prefix: &str) -> Result<Vec<String>, String> {
        let size = fs::metadata(path).ok().filter(|about| about.is_file()).map(|about| about.len()).ok_or("only a file can be imported")?;
        if size != format::SAVE_SIZE as u64 {
            return Err(format!("not a Super Mario Galaxy 2 save ({size} bytes, not {})", format::SAVE_SIZE));
        }
        self.import(&fs::read(path).map_err(|e| format!("the file cannot be read ({e})"))?, prefix)
    }

    pub fn duplicate(&self, id: &str) -> io::Result<String> {
        let name = self.get(id).map(|profile| profile.name).unwrap_or_default();
        let room = NAME_LENGTH - COPY.len();
        let copy = self.create(&(name.chars().take(room).collect::<String>() + COPY))?;
        for entry in fs::read_dir(self.folder(id))?.flatten().filter(|entry| entry.file_name() != NAME_FILE) {
            fs::copy(entry.path(), self.folder(&copy).join(entry.file_name()))?;
        }
        Ok(copy)
    }

    /// Returns whether `name` can be one.
    pub fn rename(&self, id: &str, name: &str) -> io::Result<bool> {
        let name = clean(name);
        if name.is_empty() {
            return Ok(false);
        }
        write_whole(&self.folder(id).join(NAME_FILE), name.as_bytes())?;
        Ok(true)
    }

    /// Takes it out of the list. It is kept in the folder of removed saves.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        let removed = self.dir.join(REMOVED);
        fs::create_dir_all(&removed)?;
        let to = (1..).map(|n| removed.join(format!("{id}-{n}"))).find(|to| !to.exists()).unwrap_or_default();
        fs::rename(self.folder(id), to)
    }
}

const COPY: &str = " copy";

fn clean(name: &str) -> String {
    let name: String = name.chars().filter(|letter| !letter.is_control()).take(NAME_LENGTH).collect();
    name.trim().to_string()
}

/// Writes a file whole or not at all.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let part = path.with_extension("part");
    fs::write(&part, bytes)?;
    fs::rename(&part, path)
}

/// When a game was last saved (`then`), as it is said `now`: both seconds of the player's clock.
pub fn describe(then: u64, now: u64) -> String {
    const DAY: u64 = 86_400;
    let time = format!("{:02}:{:02}", then % DAY / 3600, then % 3600 / 60);
    match (now / DAY).saturating_sub(then / DAY) {
        0 => format!("Today {time}"),
        1 => format!("Yesterday {time}"),
        days => format!("{days} days ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Room for each block of a test save.
    const BLOCK: usize = 0x200;

    fn chunk(tag: &[u8; 4], contents: &[u8]) -> Vec<u8> {
        let size = (12 + contents.len()) as u32;
        [tag.as_slice(), &[0; 4], &size.to_be_bytes(), contents].concat()
    }

    /// What a `GALA` chunk holds for galaxies: each with its name and which of its scenarios have a star.
    fn gala_body(galaxies: &[(&str, &[bool])]) -> Vec<u8> {
        let mut body = (galaxies.len() as u16).to_be_bytes().to_vec();
        body.resize(40, 0);
        for (name, won) in galaxies {
            body.extend(format::galaxy_hash(name).to_be_bytes());
            body.extend((7 + 6 * won.len() as u16).to_be_bytes());
            body.extend([won.len() as u8, 0, 0]);
            for &star in *won {
                body.extend([0, 0, 0, 0, 0, u8::from(star)]);
            }
        }
        body
    }

    /// A save whose files are begun as `begun` has it, each with a progress block of its own.
    fn save(begun: [bool; 3]) -> Vec<u8> {
        save_with(begun, &[])
    }

    /// [`save`], with `galaxies` in the progress of every file.
    fn save_with(begun: [bool; 3], galaxies: &[(&str, &[bool])]) -> Vec<u8> {
        let mut bytes = vec![0; format::SAVE_SIZE];
        for (at, word) in [(4, 3), (8, 7), (12, format::SAVE_SIZE as u32)] {
            bytes[at..at + 4].copy_from_slice(&u32::to_be_bytes(word));
        }
        let mut at = format::HEADER_SIZE;
        for (i, name) in format::BLOCK_NAMES.iter().enumerate() {
            let entry = 16 + 16 * i;
            bytes[entry..entry + name.len()].copy_from_slice(name.as_bytes());
            bytes[entry + 12..entry + 16].copy_from_slice(&(at as u32).to_be_bytes());
            let mut contents = match i {
                6 => chunk(b"SYSC", &[0; 8]),
                _ if i % 2 == 0 => chunk(b"PLAY", &[i as u8 + 1; 8]),
                _ => chunk(b"CONF", &[u8::from(begun[i / 2])]),
            };
            let mut chunks = 1;
            if i % 2 == 0 && i < 6 && !galaxies.is_empty() {
                contents.extend(chunk(b"GALA", &gala_body(galaxies)));
                chunks = 2;
            }
            bytes[at..at + 2].copy_from_slice(&[2, chunks]);
            bytes[at + 4..at + 4 + contents.len()].copy_from_slice(&contents);
            at += BLOCK;
        }
        format::seal(&mut bytes);
        bytes
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-saves-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_begun_file_of_an_earlier_save_becomes_one_and_the_save_stays() {
        let dir = folder("earlier");
        let earlier = save([true, false, true]);
        fs::write(dir.join(SAVE_FILE), &earlier).unwrap();
        let saves = Saves::open(dir.join("profiles"), &dir).unwrap();
        assert_eq!(fs::read(dir.join(SAVE_FILE)).unwrap(), earlier);
        let third = fs::read(saves.folder("save-002").join(SAVE_FILE)).unwrap();
        let files = format::files(&third).unwrap();
        assert!(files[0].is_some() && files[1].is_none() && files[2].is_none());
        // The progress of file 3 is now file 1's.
        assert_eq!(third[format::HEADER_SIZE + 16..][..8], [5; 8]);
        assert_eq!(saves.list().len(), 2);
        // Only the first time.
        assert_eq!(Saves::open(dir.join("profiles"), &dir).unwrap().list().len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_from_elsewhere_keep_their_names_and_the_one_played_last_is_first() {
        let dir = folder("given");
        let at = |seconds| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        let given = [("Luigi", 2_000_000), ("", 1_000_000)].map(|(name, played)| Given { name: name.into(), bytes: save([true, false, false]), played: at(played) });
        Saves::begin(dir.join("profiles"), &given).unwrap();
        let saves = Saves::open(dir.join("profiles"), &dir).unwrap();
        let names: Vec<String> = saves.list().into_iter().map(|profile| profile.name).collect();
        assert_eq!(names, ["Luigi", "Save 1"]);
        assert!(saves.last().unwrap().game.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_are_made_copied_renamed_and_removed() {
        let dir = folder("list");
        let saves = Saves::open(dir.join("profiles"), &dir).unwrap();
        assert_eq!(saves.last().unwrap().name, "Save 1");
        fs::write(saves.folder("save-001").join(SAVE_FILE), save([true, false, false])).unwrap();
        let copy = saves.duplicate("save-001").unwrap();
        assert_eq!(saves.get(&copy).unwrap().name, "Save 1 copy");
        assert!(saves.get(&copy).unwrap().game.is_some());
        assert!(!saves.rename(&copy, "  ").unwrap());
        assert!(saves.rename(&copy, " Luigi\n").unwrap());
        assert_eq!(saves.get(&copy).unwrap().name, "Luigi");
        saves.set_last(&copy).unwrap();
        assert_eq!(saves.last().unwrap().id, copy);
        saves.remove(&copy).unwrap();
        assert_eq!(saves.last().unwrap().id, "save-001");
        assert!(dir.join("profiles").join(REMOVED).join(format!("{copy}-1")).join(SAVE_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_game_can_start_on_the_ship_until_its_first_star() {
        let dir = folder("ship");
        let saves = Saves::open(dir.join("profiles"), &dir).unwrap();
        let plain = saves.create_with("Plain", false).unwrap();
        let ship = saves.create_with("Ship", true).unwrap();
        assert!(!saves.get(&plain).unwrap().skip_prologue && saves.get(&ship).unwrap().skip_prologue);
        let copy = saves.duplicate(&ship).unwrap();
        assert!(saves.get(&copy).unwrap().skip_prologue);
        fs::write(saves.folder(&ship).join(SAVE_FILE), save([true, false, false])).unwrap();
        assert!(saves.get(&ship).unwrap().skip_prologue, "begun, with no star yet");
        fs::write(saves.folder(&ship).join(SAVE_FILE), save_with([true, false, false], &[("SomeGalaxy", &[true])])).unwrap();
        assert!(!saves.get(&ship).unwrap().skip_prologue);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn green_stars_are_counted_among_the_stars_won() {
        let dir = folder("green");
        let saves = Saves::open(dir.join("profiles"), &dir).unwrap();
        let galaxies: [(&str, &[bool]); 2] =
            [("AbekobeGalaxy", &[true, true, false, false]), ("BigGalaxy", &[true, false, false, false, false, false])];
        fs::write(saves.folder("save-001").join(SAVE_FILE), save_with([true, false, false], &galaxies)).unwrap();
        let game = saves.get("save-001").unwrap().game.unwrap();
        assert_eq!((game.stars, game.green_stars), (3, 0));
        // The second scenario of one galaxy and the first of the other are green.
        saves.set_green(GreenStars::new([(format::galaxy_hash("AbekobeGalaxy"), 0b10), (format::galaxy_hash("BigGalaxy"), 0b1)]));
        let game = saves.get("save-001").unwrap().game.unwrap();
        assert_eq!((game.stars, game.green_stars), (3, 2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn galaxies_are_named_by_the_hash_the_game_uses() {
        assert_eq!(format::galaxy_hash("AbekobeGalaxy"), 0x01db);
        assert_eq!(format::galaxy_hash("BigGalaxy"), 0x6c10);
    }

    #[test]
    fn every_game_file_of_an_imported_save_is_a_save_of_its_own() {
        let dir = folder("import");
        let saves = Saves::open(dir.join("profiles"), &dir).unwrap();
        let ids = saves.import(&save([true, false, true]), "Imported").unwrap();
        let names: Vec<String> = ids.iter().map(|id| saves.get(id).unwrap().name).collect();
        assert_eq!(names, ["Imported 1", "Imported 3"]);
        assert!(ids.iter().all(|id| saves.get(id).unwrap().game.is_some()));
        // A file on disk, as dropped on the window.
        fs::write(dir.join("dropped.bin"), save([false, true, false])).unwrap();
        let more = saves.import_file(&dir.join("dropped.bin"), "Imported").unwrap();
        assert_eq!(saves.get(&more[0]).unwrap().name, "Imported 2");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_no_save_says_why() {
        let dir = folder("refused");
        let saves = Saves::open(dir.join("profiles"), &dir).unwrap();
        let count = saves.list().len();
        let said = |bytes: &[u8]| saves.import(bytes, "Imported").unwrap_err();
        assert_eq!(said(&[0; 10]), "not a Super Mario Galaxy 2 save (10 bytes, not 12448)");
        assert!(said(&vec![0; format::SAVE_SIZE]).contains("header version 0, not 3"));
        let mut damaged = save([true; 3]);
        damaged[format::SAVE_SIZE - 1] ^= 1;
        assert!(said(&damaged).contains("checksum mismatch (damaged or edited file)"));
        assert_eq!(said(&save([false; 3])), "the save has no game files");
        fs::write(dir.join("short.bin"), [1u8; 5]).unwrap();
        assert!(saves.import_file(&dir.join("short.bin"), "Imported").unwrap_err().contains("5 bytes"));
        assert_eq!(saves.import_file(&dir, "Imported").unwrap_err(), "only a file can be imported");
        assert_eq!(saves.list().len(), count, "nothing is made for a file that is refused");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_save_is_none() {
        let mut bytes = save([true; 3]);
        bytes[format::SAVE_SIZE - 1] ^= 1;
        assert!(format::files(&bytes).is_none() && format::only_file(&bytes, 1).is_none());
    }

    #[test]
    fn the_last_save_is_told_by_its_day() {
        let day = 86_400;
        assert_eq!(describe(10 * day + 3660, 10 * day + 7200), "Today 01:01");
        assert_eq!(describe(9 * day + 86_000, 10 * day), "Yesterday 23:53");
        assert_eq!(describe(7 * day, 10 * day), "3 days ago");
    }
}
