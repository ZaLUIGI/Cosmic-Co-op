//! Private copies of the game's models for the figures of other players: the same archives under
//! names of their own, so that a figure never shares model data with the player's own Mario, Luigi
//! or Yoshi. Made again only when the game's files or this list change.

use std::collections::{BTreeMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use sb4_assets::archive::Archive;
use sb4_assets::encode::rarc_build;
use sb4_coop::archives::{COSTUMES, YOSHI, YOSHI_HAND_L, YOSHI_HAND_R, YOSHI_SET, YOSHI_SUIT};
use sb4_settings::Character;

mod bubble;
mod paint;
mod yoshi_suits;

pub use paint::{YOSHI_TEXTURES, rainbow_paint, yoshi_paint};
pub use yoshi_suits::{rainbow_place, suit_paint};
pub(crate) use paint::section;

/// Goes up when the copies come out differently from the same game.
const VERSION: u32 = 3;

/// The animations a copy of Yoshi has: a figure is posed by its player's joints.
const YOSHIS_ANIMATIONS: [&str; 3] = [".btp", ".brk", ".bva"];
/// Archives copied as they are, with the model renamed.
const BODIES: [&str; 20] = [
    "Mario",
    "MarioFace",
    "MarioHandL",
    "MarioHandR",
    "Luigi",
    "LuigiFace",
    "Tamakoro",
    "GliBird",
    "WaterBullet",
    "TeresaMario",
    "TeresaLuigi",
    "Teresa",
    "RockMario",
    "RockLuigi",
    "HopperMario",
    "HopperLuigi",
    YOSHI,
    YOSHI_HAND_L,
    YOSHI_HAND_R,
    YOSHI_SUIT,
];
/// Archives copied once more for each player slot, so that each figure can be painted for its player.
const SLOTTED: [&str; 11] =
    ["Mario", "Luigi", "TeresaMario", "TeresaLuigi", "Teresa", "RockMario", "RockLuigi", YOSHI, YOSHI_HAND_L, YOSHI_HAND_R, YOSHI_SUIT];
const SLOTS: usize = 4;
/// A model file is named after its archive.
const MODEL_ENDINGS: [&str; 2] = [".bdl", ".bmd"];
const BUBBLE: &str = "WaterBullet";
type Files = BTreeMap<String, Vec<u8>>;

/// The game's archives of ObjectData that the copies are made from, as they lie on the disc.
struct Sources(BTreeMap<&'static str, Vec<u8>>);

impl Sources {
    /// Each from the first of the folders that has it.
    fn read(objects: &[PathBuf]) -> Sources {
        let read = |name| objects.iter().find_map(|folder| std::fs::read(folder.join(format!("{name}.arc"))).ok());
        Sources(bodies().filter_map(|name| Some((name, read(name)?))).collect())
    }

    fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// The files at the root of an archive.
    fn files(&self, name: &str) -> Result<Files, String> {
        let archive =
            Archive::open(self.0.get(name).ok_or(format!("{name}.arc is not there"))?.clone()).ok_or(format!("{name}.arc is not an archive"))?;
        Ok(archive.files.iter().filter(|file| !file.path.contains('/')).map(|file| (file.path.clone(), archive.bytes(file).to_vec())).collect())
    }

    fn stamp(&self) -> String {
        let mut hasher = DefaultHasher::new();
        (VERSION, &self.0).hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    /// The archives that are to be made from these sources.
    fn outputs(&self) -> Vec<String> {
        let mut names = Vec::new();
        names.extend(bodies().filter(|b| self.has(b)).map(body_name));
        for body in slotted().filter(|b| self.has(b)) {
            names.extend((0..SLOTS).map(|slot| slot_name(body, slot)));
        }
        if self.has(BUBBLE) {
            names.extend(Character::ALL.map(bubble_name));
        }
        names
    }
}

fn bodies() -> impl Iterator<Item = &'static str> {
    BODIES.into_iter().chain(COSTUMES)
}

fn slotted() -> impl Iterator<Item = &'static str> {
    SLOTTED.into_iter().chain(COSTUMES)
}

fn body_name(body: &str) -> String {
    format!("Coop{body}")
}

fn slot_name(body: &str, slot: usize) -> String {
    format!("Coop{body}{slot}")
}

fn bubble_name(character: Character) -> String {
    format!("CoopWaterBullet{}", character.number())
}

/// Makes the copies for the extracted game in `disc`, and the models in `costumes` laid out as its files, unless they are there and up to date, and
/// returns the folder that holds them, laid out as the disc's `files`. An archive that cannot be
/// made is left out, so that the game's own models serve.
pub fn prepare(disc: &Path, costumes: &Path, folder: PathBuf) -> PathBuf {
    let sources = Sources::read(&object_folders(disc, costumes));
    let out = folder.join("ObjectData");
    let stamp_file = folder.join("coop-models.stamp");
    let stamp = sources.stamp();
    let current = std::fs::read_to_string(&stamp_file).is_ok_and(|made| made == stamp);
    if current && sources.outputs().iter().all(|name| out.join(format!("{name}.arc")).is_file()) {
        return folder;
    }
    let _ = std::fs::remove_file(&stamp_file);
    let errors: Vec<String> =
        [make_bodies, make_slotted, make_bubbles].iter().filter_map(|make| make(&sources, &out).err()).collect();
    for error in &errors {
        eprintln!("[coop] {error}");
    }
    if errors.is_empty() {
        let _ = std::fs::write(&stamp_file, stamp);
    }
    folder
}

fn object_folders(disc: &Path, costumes: &Path) -> [PathBuf; 2] {
    [costumes.join("ObjectData"), disc.join("files").join("ObjectData")]
}

/// Writes one archive that holds `files`, with `name` as its root.
fn write_archive(out: &Path, name: &str, files: Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let files: Vec<(&str, Vec<u8>)> = files.iter().map(|(file, bytes)| (file.as_str(), bytes.clone())).collect();
    let path = out.join(format!("{name}.arc"));
    crate::patch::write(&path, &rarc_build(name, &files)).map_err(|e| format!("{}: {e}", path.display()))
}

fn has_extension(name: &str, extensions: &[&str]) -> bool {
    name.len() > 4 && extensions.iter().any(|ext| name.ends_with(ext))
}

/// The files of an archive that go into its copies. Yoshi's textures get names of their own: every model with the game's
/// is painted as the player's.
fn files_to_copy(sources: &Sources, body: &str) -> Result<Files, String> {
    let mut files = sources.files(body)?;
    if YOSHI_SET.contains(&body) {
        let model = format!("{body}{}", MODEL_ENDINGS[0]);
        files.retain(|name, _| *name == model || has_extension(name, &YOSHIS_ANIMATIONS));
        if !files.get_mut(&model).is_some_and(|bdl| paint::rename_textures(bdl)) {
            return Err(format!("{model} has no textures where they were expected"));
        }
    }
    Ok(files)
}

/// Writes the archive's files as `name`, which its model then carries as well.
fn write_renamed(out: &Path, files: &Files, body: &str, name: &str) -> Result<(), String> {
    let of = |file: &String| match file.strip_prefix(body) {
        Some(ending) if MODEL_ENDINGS.contains(&ending) => format!("{name}{ending}"),
        _ => file.clone(),
    };
    write_archive(out, name, files.iter().map(|(file, bytes)| (of(file), bytes.clone())).collect())
}

fn has_model(files: &Files, body: &str) -> bool {
    MODEL_ENDINGS.iter().any(|ending| files.contains_key(&format!("{body}{ending}")))
}

fn make_bodies(sources: &Sources, out: &Path) -> Result<(), String> {
    for body in bodies().filter(|b| sources.has(b)) {
        let files = files_to_copy(sources, body)?;
        if has_model(&files, body) {
            write_renamed(out, &files, body, &body_name(body))?;
        }
    }
    Ok(())
}

fn make_slotted(sources: &Sources, out: &Path) -> Result<(), String> {
    for body in slotted().filter(|b| sources.has(b)) {
        let files = files_to_copy(sources, body)?;
        if has_model(&files, body) {
            for slot in 0..SLOTS {
                write_renamed(out, &files, body, &slot_name(body, slot))?;
            }
        }
    }
    Ok(())
}

fn make_bubbles(sources: &Sources, out: &Path) -> Result<(), String> {
    if !sources.has(BUBBLE) {
        return Ok(());
    }
    let files = sources.files(BUBBLE)?;
    let model = format!("{BUBBLE}.bdl");
    let Some(bdl) = files.get(&model) else { return Ok(()) };
    for character in Character::ALL {
        let mut tinted = bdl.clone();
        if !bubble::tint_bubble(&mut tinted, character.colour()) {
            return Err(format!("{model} is not the bubble model expected"));
        }
        let name = bubble_name(character);
        let mut out_files = vec![(format!("{name}.bdl"), tinted)];
        out_files.extend(files.iter().filter(|(n, _)| **n != model).map(|(n, bytes)| (n.clone(), bytes.clone())));
        write_archive(out, &name, out_files)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("sb4-coop-models-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    /// A disc whose ObjectData holds only Mario.arc, with `colour` as its model's contents.
    fn disc_with_mario(colour: u8) -> PathBuf {
        let disc = scratch("disc");
        let objects = disc.join("files").join("ObjectData");
        std::fs::create_dir_all(&objects).unwrap();
        let archive = rarc_build("Mario", &[("Mario.bdl", vec![colour; 40]), ("Run.bck", vec![7; 12])]);
        std::fs::write(objects.join("Mario.arc"), archive).unwrap();
        disc
    }

    #[test]
    fn the_names_are_as_the_game_looks_for_them() {
        assert_eq!(slot_name(YOSHI_HAND_R, 2), "CoopYoshiHandR2");
        assert_eq!(body_name("MarioFace"), "CoopMarioFace");
        assert_eq!(slot_name("Mario", 3), "CoopMario3");
        assert_eq!(bubble_name(Character::Custom4), "CoopWaterBullet14");
    }

    #[test]
    fn an_archive_reads_back_whole() {
        let folder = scratch("write");
        let files = vec![("CoopA.bdl".to_string(), vec![1; 50]), ("Walk.bck".to_string(), vec![2; 33])];
        write_archive(&folder, "CoopA", files.clone()).unwrap();
        let archive = Archive::open(std::fs::read(folder.join("CoopA.arc")).unwrap()).unwrap();
        for (name, bytes) in &files {
            assert_eq!(archive.bytes(archive.files.iter().find(|f| f.path == *name).unwrap()), bytes);
        }
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn copies_are_made_once_and_again_when_the_game_changes() {
        let (disc, folder) = (disc_with_mario(1), scratch("made"));
        prepare(&disc, Path::new("none"), folder.clone());
        let slot = folder.join("ObjectData").join("CoopMario2.arc");
        assert!(folder.join("ObjectData").join("CoopMario.arc").is_file() && slot.is_file());
        let model = |path: &Path| {
            let archive = Archive::open(std::fs::read(path).unwrap()).unwrap();
            archive.bytes(archive.files.iter().find(|f| f.path.ends_with(".bdl")).unwrap()).to_vec()
        };
        assert_eq!(model(&slot), vec![1; 40]);

        std::fs::write(&slot, b"left alone").unwrap();
        prepare(&disc, Path::new("none"), folder.clone());
        assert_eq!(std::fs::read(&slot).unwrap(), b"left alone");

        let changed = disc_with_mario(9);
        prepare(&changed, Path::new("none"), folder.clone());
        assert_eq!(model(&slot), vec![9; 40]);
        for path in [disc, changed, folder] {
            let _ = std::fs::remove_dir_all(path);
        }
    }

    /// Needs the unpacked game: set SB4_DISC to its folder (the one holding `files`).
    #[test]
    #[ignore]
    fn the_unpacked_game_gives_every_copy() {
        let disc = PathBuf::from(std::env::var("SB4_DISC").expect("SB4_DISC"));
        let folder = scratch("game");
        let costumes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../costumes");
        prepare(&disc, &costumes, folder.clone());
        let sources = Sources::read(&object_folders(&disc, &costumes));
        let outputs = sources.outputs();
        assert!(folder.join("coop-models.stamp").is_file(), "an archive could not be made");
        for name in &outputs {
            let archive = Archive::open(std::fs::read(folder.join("ObjectData").join(format!("{name}.arc"))).unwrap())
                .unwrap_or_else(|| panic!("{name} does not read back"));
            let model = archive.files.iter().find(|f| MODEL_ENDINGS.iter().any(|ending| f.path == format!("{name}{ending}"))).unwrap_or_else(|| panic!("{name} has no model"));
            assert!(archive.bytes(model).starts_with(b"J3D2"), "{name}");
        }
        for body in bodies().filter(|b| sources.has(b)) {
            let (from, copy) = (
                sources.files(body).unwrap(),
                Archive::open(std::fs::read(folder.join("ObjectData").join(format!("{}.arc", body_name(body)))).unwrap()).unwrap(),
            );
            for (name, bytes) in from.iter().filter(|(n, _)| !MODEL_ENDINGS.iter().any(|ending| **n == format!("{body}{ending}"))) {
                assert_eq!(copy.bytes(copy.files.iter().find(|f| f.path == *name).unwrap()), bytes, "{body}/{name}");
            }
        }
        println!("{} archives:\n{}", outputs.len(), outputs.join("\n"));
        let _ = std::fs::remove_dir_all(folder);
    }
}
