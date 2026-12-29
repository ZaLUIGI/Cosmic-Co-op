//! Riivolution mods: the disc's files a mod replaces with its own.
//!
//! A mod is a folder laid out as the root of an SD card for Riivolution: `riivolution/*.xml`
//! (each a `<wiidisc version="1">` with its options and patches) and the files they name, and
//! optionally `riivolution/config/SB4E.xml`, the choices made in Riivolution or Dolphin. Without
//! that file every option takes its first choice: turning a mod on means playing it.
//!
//! What is applied: `<file disc= external=>` and `<folder disc= external= recursive=>` that
//! replace whole files the disc has, or add ones it does not have (`create`, for a path from
//! the disc's root, as Dolphin does); `<memory>` patches, written into the game's memory
//! before it starts (code they change runs in [`crate::mods`]'s interpreter: see there); and
//! `<savegame>`, a save of the mod's own in its folder. Not applied, and said in the log: parts
//! of a file (`offset`, `fileoffset`, `length`), a whole `main.dol`, and Ocarina hooks.
//!
//! The reading of the XML follows twoxy's `runtime/include/hle/riivolution_contract.h`
//! (github.com/adriadam10/twoxy, GPL-3.0, commit ec226e8), itself a port of Dolphin's
//! `Source/Core/DiscIO/RiivolutionParser.cpp` and the path rules of its `RiivolutionPatcher.cpp`
//! (dolphin-emu/dolphin, GPL-2.0-or-later).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One disc file and the file of a mod that the game reads in its place.
#[derive(Debug, Clone, PartialEq)]
pub struct Replacement {
    /// Its path in the disc's file tree, as [`sb4_disc::Fst`] gives it (`StageData/X/X.arc`).
    pub disc: String,
    pub host: PathBuf,
}

/// A write into the game's memory before it starts (Riivolution's `<memory>`).
#[derive(Debug, Clone, PartialEq)]
pub struct Memory {
    /// Where (`offset | 0x80000000`); with `search`, ignored.
    pub address: u32,
    pub value: Vec<u8>,
    /// Written only where memory holds these bytes (none: always). With `search`, what is
    /// looked for.
    pub original: Vec<u8>,
    /// Look for `original` in memory, a step of `align` at a time, and write at the first
    /// place it is found.
    pub search: bool,
    pub align: u32,
    /// The mod and patch it is of, for the log.
    pub from: String,
    /// Which of the mods it is of: what it says memory holds is asked of memory without the other
    /// mods' writes, and with those of the mods before it only where it is not there otherwise.
    pub of: usize,
}

/// A mod's save of its own: the folder the game's save is kept in while the mod is on.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveFolder {
    pub dir: PathBuf,
    /// Copy the player's save there first, when the folder has none yet.
    pub clone: bool,
    pub from: String,
}

/// What the mods given replace (the first winning where two replace the same file), the files
/// they add, the memory they change and the save they keep, and what of them could not be
/// applied, in words for the log.
#[derive(Debug, Default)]
pub struct Applied {
    pub replacements: Vec<Replacement>,
    /// Files the disc does not have: `disc` from the files' root, without a leading `/`.
    pub additions: Vec<Replacement>,
    /// In the order to write them: where two write the same place, the first mod's last.
    pub memory: Vec<Memory>,
    pub save: Option<SaveFolder>,
    pub skipped: Vec<String>,
}

#[derive(Debug, Default, Clone)]
struct Patch {
    id: String,
    root: String,
    files: Vec<FilePatch>,
    folders: Vec<FolderPatch>,
    memory: Vec<MemoryPatch>,
    saves: Vec<SavePatch>,
    others: Vec<String>,
}

#[derive(Debug, Default, Clone)]
struct MemoryPatch {
    offset: u32,
    value: String,
    valuefile: String,
    original: String,
    ocarina: bool,
    search: bool,
    align: u32,
}

#[derive(Debug, Default, Clone)]
struct SavePatch {
    external: String,
    clone: bool,
}

#[derive(Debug, Default, Clone)]
struct FilePatch {
    disc: String,
    external: String,
    create: bool,
    partial: bool,
}

#[derive(Debug, Default, Clone)]
struct FolderPatch {
    disc: String,
    external: String,
    create: bool,
    recursive: bool,
}

#[derive(Debug, Default)]
struct Choice {
    patches: Vec<(String, HashMap<String, String>)>,
}

#[derive(Debug, Default)]
struct OptionNode {
    id: String,
    /// Section name and option name: Riivolution's id for an option without one.
    full_name: String,
    /// 1-based; 0 is off.
    selected: u32,
    choices: Vec<Choice>,
}

#[derive(Debug, Default)]
struct Disc {
    game: Option<String>,
    /// The versions of the game the mod is for, by their letter in the game's ID (`E`, `P`, `J`,
    /// `W`): `<region type="E"/>` under `<id>`. None named means any.
    regions: Vec<String>,
    options: Vec<OptionNode>,
    patches: Vec<Patch>,
}

/// A number as Riivolution writes one: decimal or `0x` hexadecimal.
fn number(text: &str) -> Option<u32> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

fn flag(node: roxmltree::Node, name: &str, default: bool) -> bool {
    match node.attribute(name) {
        Some("true" | "1" | "yes") => true,
        Some("false" | "0" | "no") => false,
        _ => default,
    }
}

fn params(node: roxmltree::Node, mut inherited: HashMap<String, String>) -> HashMap<String, String> {
    for param in node.children().filter(|n| n.has_tag_name("param")) {
        inherited.insert(param.attribute("name").unwrap_or("").to_string(), param.attribute("value").unwrap_or("").to_string());
    }
    inherited
}

fn parse(xml: &str) -> Option<Disc> {
    let document = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')).ok()?;
    let root = document.root_element();
    if !root.has_tag_name("wiidisc") || root.attribute("version").and_then(number) != Some(1) {
        return None;
    }
    let default_root = root.attribute("root").unwrap_or("").to_string();
    let mut disc = Disc::default();
    for node in root.children().filter(roxmltree::Node::is_element) {
        match node.tag_name().name() {
            "id" => {
                disc.game = node.attribute("game").map(str::to_string);
                disc.regions = node.children().filter(|n| n.has_tag_name("region")).filter_map(|n| n.attribute("type")).map(str::to_string).collect();
            }
            "options" => {
                for section in node.children().filter(|n| n.has_tag_name("section")) {
                    let section_name = section.attribute("name").unwrap_or("");
                    for option in section.children().filter(|n| n.has_tag_name("option")) {
                        let option_params = params(option, HashMap::new());
                        let choices = option
                            .children()
                            .filter(|n| n.has_tag_name("choice"))
                            .map(|choice| {
                                let choice_params = params(choice, option_params.clone());
                                let patches = choice
                                    .children()
                                    .filter(|n| n.has_tag_name("patch"))
                                    .map(|p| (p.attribute("id").unwrap_or("").to_string(), params(p, choice_params.clone())))
                                    .collect();
                                Choice { patches }
                            })
                            .collect();
                        disc.options.push(OptionNode {
                            id: option.attribute("id").unwrap_or("").to_string(),
                            full_name: format!("{section_name}{}", option.attribute("name").unwrap_or("")),
                            selected: option.attribute("default").and_then(number).unwrap_or(0),
                            choices,
                        });
                    }
                }
            }
            "patch" => {
                let mut patch = Patch {
                    id: node.attribute("id").unwrap_or("").to_string(),
                    root: node.attribute("root").filter(|r| !r.is_empty()).unwrap_or(&default_root).to_string(),
                    ..Patch::default()
                };
                for item in node.children().filter(roxmltree::Node::is_element) {
                    let text = |name: &str| item.attribute(name).unwrap_or("").to_string();
                    match item.tag_name().name() {
                        "file" => patch.files.push(FilePatch {
                            disc: text("disc"),
                            external: text("external"),
                            create: flag(item, "create", false),
                            partial: ["offset", "fileoffset", "length"].iter().any(|a| item.attribute(*a).and_then(number).is_some_and(|n| n != 0)),
                        }),
                        "folder" => patch.folders.push(FolderPatch {
                            disc: text("disc"),
                            external: text("external"),
                            create: flag(item, "create", false),
                            recursive: flag(item, "recursive", true),
                        }),
                        "memory" => patch.memory.push(MemoryPatch {
                            offset: item.attribute("offset").and_then(number).unwrap_or(0),
                            value: text("value"),
                            valuefile: text("valuefile"),
                            original: text("original"),
                            ocarina: flag(item, "ocarina", false),
                            search: flag(item, "search", false),
                            align: item.attribute("align").and_then(number).unwrap_or(1),
                        }),
                        // (Riivolution's default is to copy the player's save in.)
                        "savegame" => patch.saves.push(SavePatch { external: text("external"), clone: flag(item, "clone", true) }),
                        other => patch.others.push(other.to_string()),
                    }
                }
                disc.patches.push(patch);
            }
            _ => {}
        }
    }
    Some(disc)
}

/// The choices of `riivolution/config/<id>.xml`: option id and choice.
fn parse_config(xml: &str) -> Option<Vec<(String, u32)>> {
    let document = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')).ok()?;
    let root = document.root_element();
    if !root.has_tag_name("riivolution") || root.attribute("version").and_then(number) != Some(2) {
        return None;
    }
    Some(
        root.children()
            .filter(|n| n.has_tag_name("option"))
            .map(|n| (n.attribute("id").unwrap_or("").to_string(), n.attribute("default").and_then(number).unwrap_or(0)))
            .collect(),
    )
}

/// `{$name}` in `text` replaced by its value.
fn fill(text: &str, values: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: while !rest.is_empty() {
        for (name, value) in values {
            if let Some(after) = rest.strip_prefix(name.as_str()) {
                out.push_str(value);
                rest = after;
                continue 'outer;
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The patches the choices turn on, with their `{$…}` filled in.
fn chosen(disc: &Disc, game_id: &str) -> Vec<Patch> {
    let mut out = Vec::new();
    for option in &disc.options {
        let Some(choice) = option.selected.checked_sub(1).and_then(|i| option.choices.get(i as usize)) else {
            continue;
        };
        for (id, params) in &choice.patches {
            let Some(patch) = disc.patches.iter().find(|p| &p.id == id) else { continue };
            let mut values = vec![
                ("{$__gameid}".to_string(), game_id.get(..3).unwrap_or("").to_string()),
                ("{$__region}".to_string(), game_id.get(3..4).unwrap_or("").to_string()),
                ("{$__maker}".to_string(), game_id.get(4..6).unwrap_or("").to_string()),
            ];
            values.extend(params.iter().map(|(k, v)| (format!("{{${k}}}"), v.clone())));
            let mut patch = patch.clone();
            patch.root = fill(&patch.root, &values);
            for file in &mut patch.files {
                file.disc = fill(&file.disc, &values);
                file.external = fill(&file.external, &values);
            }
            for folder in &mut patch.folders {
                folder.disc = fill(&folder.disc, &values);
                folder.external = fill(&folder.external, &values);
            }
            // (As Dolphin: not in a memory patch's value or original.)
            for memory in &mut patch.memory {
                memory.valuefile = fill(&memory.valuefile, &values);
            }
            for save in &mut patch.saves {
                save.external = fill(&save.external, &values);
            }
            out.push(patch);
        }
    }
    out
}

/// The largest XML file read: the ones mods come with are a few kilobytes, and a file is held
/// whole in memory several times over while it is read.
const MOST_XML: u64 = 4 << 20;
/// How deep a mod's folder is followed, and how many of its files are looked at: far past any
/// mod there is, and an end to a folder made to have none.
const MOST_DEPTH: usize = 32;
const MOST_FILES: usize = 200_000;

/// A small text file of a mod, whole; `None` for one that is not there, is not a plain file, is
/// larger than `MOST_XML`, or cannot be read.
fn small_text(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MOST_XML {
        return None;
    }
    std::fs::read(path).ok().map(sb4_disc::text::decode)
}

/// A path the XML gives, inside the mod's folder: from the mod's root when it starts with `/`,
/// else from the patch's root. `None` when it would leave the folder or uses `\` or `:` (on
/// Windows a part such as `C:` is a drive, and joining it to a path leaves that path altogether).
fn inside(sd_root: &Path, patch_root: &Path, path: &str) -> Option<PathBuf> {
    if path.contains(['\\', ':', '\0']) {
        return None;
    }
    let mut out = if path.starts_with('/') { sd_root.to_path_buf() } else { patch_root.to_path_buf() };
    let floor = sd_root.components().count();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if out.components().count() <= floor || !out.pop() {
                    return None;
                }
            }
            part => out.push(part),
        }
    }
    // Whatever the parts were, the result is under the mod's folder or it is not used.
    out.starts_with(sd_root).then_some(out)
}

/// `path` as it is on the disk, its parts found in any letter case: Riivolution reads an SD
/// card (FAT, where case does not matter) and mods are made on Windows, so the XML may write
/// `Mod/Files` for a folder `mod/files`. As given, where nothing matches.
/// Two folders whose names differ only in case (`Music` and `music`, made on a disk that tells
/// them apart) are one on the SD card: every one is looked in, the name as written first.
fn on_disk(path: &Path) -> PathBuf {
    if path.exists() {
        return path.to_path_buf();
    }
    let parts: Vec<_> = path.components().collect();
    // The root (and the drive, on Windows) as given; below it, each part in any case.
    let from = parts.iter().take_while(|c| matches!(c, std::path::Component::Prefix(_) | std::path::Component::RootDir)).count();
    let start: PathBuf = parts[..from].iter().collect();
    found_in(&start, &parts[from..]).unwrap_or_else(|| path.to_path_buf())
}

fn found_in(dir: &Path, rest: &[std::path::Component]) -> Option<PathBuf> {
    let Some((part, rest)) = rest.split_first() else { return Some(dir.to_path_buf()) };
    let wanted = part.as_os_str().to_string_lossy().to_lowercase();
    let mut matches: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().to_lowercase() == wanted)
        .map(|e| e.path())
        .collect();
    matches.sort_by_key(|p| p.file_name() != Some(part.as_os_str()));
    matches.into_iter().find_map(|candidate| {
        if rest.is_empty() {
            Some(candidate)
        } else {
            found_in(&candidate, rest)
        }
    })
}

/// Bytes as Riivolution writes them in `value` and `original`: hexadecimal, two digits a byte,
/// `0x` before them or not. `None` for anything else.
fn hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    let text = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    if text.len() % 2 != 0 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}

/// The largest file a memory patch writes: the code mods load is a few hundred kilobytes.
const MOST_VALUE: u64 = 16 << 20;

/// The files a mod adds, by their path in lower case: the path as written, and the mod's file.
type Added = HashMap<String, (String, PathBuf)>;

/// A new file `target` (from the disc's root, a `/` before it) of `host`, for the mod `name`.
fn add(added: &mut Added, skipped: &mut Vec<String>, name: &str, target: &str, host: PathBuf) {
    let path: Vec<&str> = target.split('/').filter(|p| !p.is_empty()).collect();
    // The game is given the path as the disc's table holds it, and the files of the disc are
    // looked up by their names made safe for the host's folders: a name that would change so
    // is not added.
    if path.is_empty() || path.iter().any(|p| sb4_disc::safe_name(p) != *p) {
        skipped.push(format!("{name}: new file {target}, whose name cannot be a disc's here"));
        return;
    }
    let path = path.join("/");
    added.insert(path.to_lowercase(), (path, host));
}

/// The disc's files, found as Riivolution finds the file a patch names.
struct DiscFiles<'a> {
    /// By the whole path, in lower case.
    by_path: HashMap<String, &'a String>,
    /// By the file's name alone, in lower case: the first in the table's order.
    by_name: HashMap<String, &'a String>,
}

impl<'a> DiscFiles<'a> {
    fn new(files: &'a [String], skipped: &mut Vec<String>) -> DiscFiles<'a> {
        let mut by_path = HashMap::new();
        let mut by_name = HashMap::new();
        for file in files {
            if let Some(other) = by_path.insert(file.to_lowercase(), file) {
                skipped.push(format!("the disc has {other} and {file}, which differ only in case: a mod replaces the second"));
            }
            let name = file.rsplit('/').next().unwrap_or(file).to_lowercase();
            by_name.entry(name).or_insert(file);
        }
        DiscFiles { by_path, by_name }
    }

    /// The file `disc` names: from the top of the tree when it starts with `/`, else the first
    /// file with that name anywhere (Dolphin's `ApplyFilePatchToFST`). Any letter case.
    fn find(&self, disc: &str) -> Option<&'a String> {
        match disc.strip_prefix('/') {
            Some(path) => self.by_path.get(&path.to_lowercase()).copied(),
            None => self.by_name.get(&disc.to_lowercase()).copied(),
        }
    }
}

/// A folder patch's disc path and a name in it, joined as Dolphin's `ApplyFolderPatchToFST`
/// does: an empty `disc` keeps names alone, which then match a file by its name anywhere.
fn join_disc(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        return name.to_string();
    }
    format!("{}/{}", dir.strip_suffix('/').unwrap_or(dir), name.strip_prefix('/').unwrap_or(name))
}

/// The files the mods replace. `mods` are the mods' folders in order of precedence, the first
/// winning; `disc_files` the disc's file paths, which a replacement must name (in any case).
pub fn apply(mods: &[PathBuf], game_id: &str, disc_files: &[String]) -> Applied {
    let mut applied = Applied::default();
    let disc_files = DiscFiles::new(disc_files, &mut applied.skipped);
    let mut chosen_by_disc: HashMap<String, PathBuf> = HashMap::new();
    let mut added: Added = HashMap::new();
    // Later mods first, so that earlier ones overwrite what they replace.
    for (of, sd_root) in mods.iter().enumerate().rev() {
        let name = sd_root.file_name().map_or_else(|| sd_root.display().to_string(), |n| n.to_string_lossy().into_owned());
        let mut mod_save: Option<SaveFolder> = None;
        let xml_dir = on_disk(&sd_root.join("riivolution"));
        let config = small_text(&on_disk(&xml_dir.join("config").join(format!("{}.xml", game_id.get(..4).unwrap_or(game_id))))).and_then(|text| parse_config(&text));
        let mut xmls: Vec<PathBuf> = std::fs::read_dir(&xml_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")) && p.is_file())
            .collect();
        xmls.sort();
        if xmls.is_empty() {
            applied.skipped.push(format!("{name}: no riivolution/*.xml"));
        }
        for xml in xmls {
            if std::fs::metadata(&xml).is_ok_and(|meta| meta.len() > MOST_XML) {
                applied.skipped.push(format!("{name}: {} is larger than {} MiB, which no mod's file of choices is: not read", xml.display(), MOST_XML >> 20));
                continue;
            }
            let Some(text) = small_text(&xml) else {
                applied.skipped.push(format!("{name}: {} could not be read", xml.display()));
                continue;
            };
            let Some(mut disc) = parse(&text) else {
                applied.skipped.push(format!("{name}: {} is not a Riivolution file", xml.display()));
                continue;
            };
            if disc.game.as_ref().is_some_and(|g| !game_id.starts_with(g.as_str())) {
                continue;
            }
            // A mod made for other versions of the game replaces files that this version lays
            // out differently: none of it is applied, and that is said.
            let version = game_id.get(3..4).unwrap_or("");
            if !disc.regions.is_empty() && !disc.regions.iter().any(|region| region.eq_ignore_ascii_case(version)) {
                applied.skipped.push(format!("{name}: {} is for other versions of the game ({}), not this one ({game_id})", xml.display(), disc.regions.join(", ")));
                continue;
            }
            for option in &mut disc.options {
                let id = if option.id.is_empty() { &option.full_name } else { &option.id };
                match &config {
                    Some(config) => {
                        if let Some((_, choice)) = config.iter().find(|(c, _)| c == id) {
                            option.selected = *choice;
                        }
                    }
                    None if option.selected == 0 && !option.choices.is_empty() => option.selected = 1,
                    None => {}
                }
            }
            for patch in chosen(&disc, game_id) {
                let Some(patch_root) = inside(sd_root, &xml_dir, &patch.root) else {
                    applied.skipped.push(format!("{name}: patch {}, whose root {} leaves the mod's folder", patch.id, patch.root));
                    continue;
                };
                for other in &patch.others {
                    applied.skipped.push(format!("{name}: <{other}> in patch {}", patch.id));
                }
                for memory in &patch.memory {
                    let from = format!("{name}: patch {}", patch.id);
                    if memory.ocarina {
                        applied.skipped.push(format!("{from}: an Ocarina hook <memory ocarina> at {:#x}", memory.offset));
                        continue;
                    }
                    let value = if memory.valuefile.is_empty() {
                        hex(&memory.value)
                    } else {
                        let file = inside(sd_root, &patch_root, &memory.valuefile).map(|p| on_disk(&p));
                        file.filter(|f| std::fs::symlink_metadata(f).is_ok_and(|m| m.is_file() && m.len() <= MOST_VALUE)).and_then(|f| std::fs::read(f).ok())
                    };
                    let original = if memory.original.is_empty() { Some(Vec::new()) } else { hex(&memory.original) };
                    match (value, original) {
                        (Some(value), Some(original)) if !value.is_empty() && (memory.offset != 0 || memory.search) => {
                            if memory.search && (original.is_empty() || memory.align == 0) {
                                applied.skipped.push(format!("{from}: a search with nothing to look for"));
                                continue;
                            }
                            applied.memory.push(Memory { address: memory.offset | 0x8000_0000, value, original, search: memory.search, align: memory.align.max(1), from: from.clone(), of });
                        }
                        (None, _) if !memory.valuefile.is_empty() => applied.skipped.push(format!("{from}: <memory> file {} is not in the mod", memory.valuefile)),
                        _ => applied.skipped.push(format!("{from}: <memory> at {:#x} with no value it can write", memory.offset)),
                    }
                }
                // A mod's first save of its own is the one kept (as Dolphin).
                if let Some(save) = patch.saves.first() {
                    match inside(sd_root, &patch_root, &save.external).map(|p| on_disk(&p)) {
                        Some(dir) if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) && dir != *sd_root => {
                            mod_save.get_or_insert(SaveFolder { dir, clone: save.clone, from: format!("{name}: patch {}", patch.id) });
                        }
                        _ => applied.skipped.push(format!("{name}: <savegame> {}, which is not a folder in the mod", save.external)),
                    }
                }
                for file in &patch.files {
                    let Some(host) = inside(sd_root, &patch_root, &file.external).map(|p| on_disk(&p)) else {
                        applied.skipped.push(format!("{name}: {} leaves the mod's folder", file.external));
                        continue;
                    };
                    let target = &file.disc;
                    if file.partial {
                        applied.skipped.push(format!("{name}: part of {target}"));
                    } else if target.eq_ignore_ascii_case("main.dol") {
                        applied.skipped.push(format!("{name}: main.dol (the game is native code here)"));
                    } else if !std::fs::symlink_metadata(&host).is_ok_and(|meta| meta.is_file()) {
                        // A plain file of the mod's own: not a link to one somewhere else.
                        applied.skipped.push(format!("{name}: {} for {target} is not in the mod", file.external));
                    } else if let Some(disc_name) = disc_files.find(target) {
                        chosen_by_disc.insert(disc_name.clone(), host);
                    } else if let Some(key) = target.strip_prefix('/').map(|t| t.split('/').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/").to_lowercase()).filter(|k| added.contains_key(k)) {
                        // A file another mod adds.
                        added.get_mut(&key).unwrap().1 = host;
                    } else if file.create && target.starts_with('/') {
                        add(&mut added, &mut applied.skipped, &name, target, host);
                    } else {
                        applied.skipped.push(format!("{name}: {target} is not on the disc"));
                    }
                }
                for folder in &patch.folders {
                    let Some(host_dir) = inside(sd_root, &patch_root, &folder.external).map(|p| on_disk(&p)) else {
                        applied.skipped.push(format!("{name}: {} leaves the mod's folder", folder.external));
                        continue;
                    };
                    if !host_dir.is_dir() {
                        applied.skipped.push(format!("{name}: folder {} is not in the mod", folder.external));
                        continue;
                    }
                    let mut stack = vec![(host_dir, folder.disc.clone(), 0usize)];
                    let mut seen = 0usize;
                    while let Some((dir, under, depth)) = stack.pop() {
                        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                            seen += 1;
                            if seen > MOST_FILES {
                                break;
                            }
                            let target = join_disc(&under, &entry.file_name().to_string_lossy());
                            let path = entry.path();
                            // By what the entry is itself: a link (or a junction, on Windows) is
                            // not followed, so that nothing outside the mod is read and a folder
                            // linked into itself has an end.
                            let Ok(kind) = entry.file_type() else { continue };
                            if kind.is_symlink() {
                                applied.skipped.push(format!("{name}: {} is a link, which is not followed", path.display()));
                            } else if kind.is_dir() {
                                if folder.recursive && depth < MOST_DEPTH {
                                    stack.push((path, target, depth + 1));
                                }
                            } else if let Some(disc_name) = disc_files.find(&target) {
                                chosen_by_disc.insert(disc_name.clone(), path);
                            } else if let Some(key) = target.strip_prefix('/').map(|t| t.split('/').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/").to_lowercase()).filter(|k| added.contains_key(k)) {
                                added.get_mut(&key).unwrap().1 = path;
                            } else if folder.create && target.starts_with('/') {
                                add(&mut added, &mut applied.skipped, &name, &target, path);
                            } else {
                                applied.skipped.push(format!("{name}: {target} is not on the disc"));
                            }
                        }
                        if seen > MOST_FILES {
                            applied.skipped.push(format!("{name}: folder {} has more than {MOST_FILES} files: the rest are not looked at", folder.external));
                            break;
                        }
                    }
                }
            }
        }
        // (The mods are gone through last first: the first one's save is the one kept.)
        if let Some(save) = mod_save {
            if let Some(later) = applied.save.replace(save) {
                applied.skipped.push(format!("{}: <savegame>, as a mod before it keeps the save", later.from));
            }
        }
    }
    let mut replacements: Vec<Replacement> = chosen_by_disc.into_iter().map(|(disc, host)| Replacement { disc, host }).collect();
    replacements.sort_by(|a, b| a.disc.cmp(&b.disc));
    applied.replacements = replacements;
    let mut additions: Vec<Replacement> = added.into_values().map(|(disc, host)| Replacement { disc, host }).collect();
    additions.sort_by(|a, b| a.disc.cmp(&b.disc));
    applied.additions = additions;
    applied
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    const XML: &str = r#"<?xml version="1.0"?>
<wiidisc version="1" root="/Mod">
  <id game="SB4" />
  <options>
    <section name="Mod">
      <option name="Enabled" id="on">
        <choice name="Yes"><patch id="files" /></choice>
      </option>
      <option name="Music">
        <param name="which" value="a" />
        <choice name="A"><patch id="music" /></choice>
        <choice name="B"><patch id="music"><param name="which" value="b" /></patch></choice>
      </option>
    </section>
  </options>
  <patch id="files">
    <folder external="files" disc="/" />
    <file external="extra/new.arc" disc="/StageData/New/New.arc" create="true" />
    <memory offset="0x80001000" value="60000000" />
  </patch>
  <patch id="music">
    <file external="music/{$which}.brstm" disc="/AudioRes/Stream/Title.brstm" />
  </patch>
</wiidisc>"#;

    #[test]
    fn memory_patches_and_a_save_of_its_own_are_read_as_riivolution_reads_them() {
        let dir = std::env::temp_dir().join(format!("sb4-riivolution-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (one, two) = (dir.join("one"), dir.join("two"));
        let xml = r#"<wiidisc version="1" root="/M">
  <id game="SB4" />
  <options><section name="S"><option name="On"><choice name="Yes"><patch id="p" /></choice></option></section></options>
  <patch id="p">
    <memory offset="0x80001800" valuefile="code/loader.bin" />
    <memory offset="0x8028389C" value="0x48000001" original="7C0802A6" />
    <memory offset="0x0" value="60000000" />
    <memory offset="0x80002000" value="xyz" />
    <memory offset="0x80002004" valuefile="code/missing.bin" />
    <memory value="60000000" original="4E800020" search="true" align="4" />
    <memory offset="0x80003000" value="60000000" ocarina="true" />
    <savegame external="/M/Save" />
    <savegame external="/M/Other" clone="false" />
  </patch>
</wiidisc>"#;
        write(&one.join("riivolution/mod.xml"), xml);
        std::fs::create_dir_all(one.join("M/code")).unwrap();
        std::fs::write(one.join("M/code/loader.bin"), [1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        write(&two.join("riivolution/mod.xml"), &xml.replace("/M/Save", "/M/TwoSave"));
        std::fs::create_dir_all(two.join("M/code")).unwrap();
        std::fs::write(two.join("M/code/loader.bin"), [9; 4]).unwrap();

        let applied = apply(&[one.clone(), two.clone()], "SB4E01", &[]);
        let memory: Vec<(u32, &[u8], &[u8], bool)> = applied.memory.iter().map(|m| (m.address, m.value.as_slice(), m.original.as_slice(), m.search)).collect();
        // The second mod's first, then the first's: the first mod's writes are the last made,
        // and win where the two write the same place.
        assert_eq!(
            memory,
            vec![
                (0x8000_1800, &[9, 9, 9, 9][..], &[][..], false),
                (0x8028_389C, &[0x48, 0, 0, 1][..], &[0x7C, 0x08, 0x02, 0xA6][..], false),
                (0x8000_0000, &[0x60, 0, 0, 0][..], &[0x4E, 0x80, 0x00, 0x20][..], true),
                (0x8000_1800, &[1, 2, 3, 4, 5, 6, 7, 8][..], &[][..], false),
                (0x8028_389C, &[0x48, 0, 0, 1][..], &[0x7C, 0x08, 0x02, 0xA6][..], false),
                (0x8000_0000, &[0x60, 0, 0, 0][..], &[0x4E, 0x80, 0x00, 0x20][..], true),
            ]
        );
        for skipped in ["no value it can write", "code/missing.bin is not in the mod", "Ocarina hook", "a mod before it keeps the save"] {
            assert!(applied.skipped.iter().any(|s| s.contains(skipped)), "{skipped}: {:?}", applied.skipped);
        }
        // The first mod's first save, copied from the player's (Riivolution's default).
        let save = applied.save.unwrap();
        assert_eq!((on_disk(&save.dir), save.clone), (on_disk(&one.join("M/Save")), true));
        assert!(save.from.starts_with("one"));
        assert_eq!(hex("0x60000000"), Some(vec![0x60, 0, 0, 0]));
        assert_eq!(hex("6000000"), None);
        assert_eq!(hex("6g"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mod_replaces_the_files_its_choices_name() {
        let dir = std::env::temp_dir().join(format!("sb4-riivolution-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let one = dir.join("one");
        write(&one.join("riivolution/mod.xml"), XML);
        write(&one.join("Mod/files/StageData/Sky/SkyMap.arc"), "map");
        write(&one.join("Mod/files/ObjectData/notondisc.arc"), "x");
        write(&one.join("Mod/extra/new.arc"), "new");
        write(&one.join("Mod/Music/a.brstm"), "a");
        write(&one.join("Mod/music/b.brstm"), "b");
        let disc = vec!["StageData/Sky/SkyMap.arc".to_string(), "AudioRes/Stream/Title.brstm".to_string()];

        let applied = apply(std::slice::from_ref(&one), "SB4E01", &disc);
        // (The files as the disk names them: where letter case does not matter, as on Windows,
        // `Music` and `music` are one folder and the file is found by the name the XML wrote.)
        let real = |path: &Path| std::fs::canonicalize(path).unwrap();
        let got: Vec<(&str, PathBuf)> = applied.replacements.iter().map(|r| (r.disc.as_str(), real(&r.host))).collect();
        assert_eq!(
            got,
            vec![("AudioRes/Stream/Title.brstm", real(&one.join("Mod/Music/a.brstm"))), ("StageData/Sky/SkyMap.arc", real(&one.join("Mod/files/StageData/Sky/SkyMap.arc")))],
            "{:?}",
            applied.skipped
        );
        // The file the disc does not have is added, by the path the XML wrote; one in a folder
        // patch without `create` is not.
        let added: Vec<(&str, PathBuf)> = applied.additions.iter().map(|r| (r.disc.as_str(), real(&r.host))).collect();
        assert_eq!(added, vec![("StageData/New/New.arc", real(&one.join("Mod/extra/new.arc")))]);
        assert!(applied.skipped.iter().any(|s| s.contains("/ObjectData/notondisc.arc is not on the disc")), "{:?}", applied.skipped);
        assert_eq!(applied.memory.len(), 1);
        assert_eq!((applied.memory[0].address, applied.memory[0].value.as_slice(), applied.memory[0].search), (0x8000_1000, &[0x60, 0, 0, 0][..], false));
        assert_eq!(applied.skipped.len(), 1, "{:?}", applied.skipped);

        // The choices remembered: music B, and the files off.
        write(&one.join("riivolution/config/SB4E.xml"), r#"<riivolution version="2"><option id="on" default="0"/><option id="ModMusic" default="2"/></riivolution>"#);
        let applied = apply(std::slice::from_ref(&one), "SB4E01", &disc);
        assert_eq!(applied.replacements, vec![Replacement { disc: "AudioRes/Stream/Title.brstm".into(), host: one.join("Mod/music/b.brstm") }]);

        // Another mod for another game changes nothing; the first mod wins over a later one.
        let two = dir.join("two");
        write(&two.join("riivolution/mod.xml"), &XML.replace("SB4", "RMG").replace("/Mod", "/Two"));
        write(&two.join("Two/music/b.brstm"), "b2");
        assert_eq!(apply(&[one.clone(), two.clone()], "SB4E01", &disc).replacements, applied.replacements);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_without_its_folder_replaces_the_first_file_of_that_name() {
        let dir = std::env::temp_dir().join(format!("sb4-riivolution-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let one = dir.join("one");
        write(
            &one.join("riivolution/mod.xml"),
            r#"<wiidisc version="1" root="/m">
  <options><section name="S"><option name="O"><choice name="Y"><patch id="p" /></choice></option></section></options>
  <patch id="p">
    <file external="map.arc" disc="skymap.arc" />
    <folder external="loose" disc="" />
    <file external="missing.arc" disc="/ObjectData/A.arc" />
    <file external="x.dol" disc="main.dol" />
  </patch>
  <patch id="q" root="/../outside"><file external="a" disc="/ObjectData/A.arc" /></patch>
</wiidisc>"#,
        );
        write(&one.join("m/map.arc"), "map");
        write(&one.join("m/loose/Title.brstm"), "t");
        write(&one.join("m/x.dol"), "x");
        let disc = vec![
            "AudioRes/Stream/Title.brstm".to_string(),
            "ObjectData/A.arc".to_string(),
            "StageData/Sky/SkyMap.arc".to_string(),
            "StageData/Sky2/SkyMap.arc".to_string(),
        ];
        let applied = apply(std::slice::from_ref(&one), "SB4E01", &disc);
        assert_eq!(
            applied.replacements,
            vec![
                Replacement { disc: "AudioRes/Stream/Title.brstm".into(), host: one.join("m/loose/Title.brstm") },
                Replacement { disc: "StageData/Sky/SkyMap.arc".into(), host: one.join("m/map.arc") },
            ]
        );
        assert!(applied.skipped.iter().any(|s| s.contains("missing.arc for /ObjectData/A.arc is not in the mod")), "{:?}", applied.skipped);
        assert!(applied.skipped.iter().any(|s| s.contains("main.dol")), "{:?}", applied.skipped);

        // A patch whose root leaves the mod is not applied, and said.
        let xml = std::fs::read_to_string(one.join("riivolution/mod.xml")).unwrap().replace(r#"<patch id="p" />"#, r#"<patch id="q" />"#);
        write(&one.join("riivolution/mod.xml"), &xml);
        let applied = apply(std::slice::from_ref(&one), "SB4E01", &disc);
        assert!(applied.replacements.is_empty());
        assert!(applied.skipped.iter().any(|s| s.contains("root /../outside leaves the mod's folder")), "{:?}", applied.skipped);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_paths_join_as_dolphin_joins_them() {
        assert_eq!(join_disc("", "a.arc"), "a.arc");
        assert_eq!(join_disc("/", "StageData"), "/StageData");
        assert_eq!(join_disc("/StageData/", "X"), "/StageData/X");
    }

    #[test]
    fn paths_stay_inside_the_mod() {
        let sd = Path::new("/sd");
        assert_eq!(inside(sd, Path::new("/sd/riivolution"), "../Mod/a"), Some(PathBuf::from("/sd/Mod/a")));
        assert_eq!(inside(sd, Path::new("/sd/x"), "/Mod/./a"), Some(PathBuf::from("/sd/Mod/a")));
        assert_eq!(inside(sd, Path::new("/sd"), "../../etc/passwd"), None);
        assert_eq!(inside(sd, Path::new("/sd"), "a\\b"), None);
        // A drive, which on Windows a path joined to it does not stay under: refused everywhere.
        for drive in ["C:/Windows/win.ini", "C:x", "c:", "Mod/D:/x", "/C:/x", "a/b:stream"] {
            assert_eq!(inside(sd, Path::new("/sd/riivolution"), drive), None, "{drive}");
        }
        assert_eq!(inside(sd, Path::new("/sd/riivolution"), "/"), Some(PathBuf::from("/sd")));
    }

    #[test]
    fn a_mod_for_other_versions_of_the_game_is_left_out_and_said() {
        let dir = std::env::temp_dir().join(format!("sb4-riiv-region-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("riivolution")).unwrap();
        std::fs::create_dir_all(dir.join("Mod")).unwrap();
        std::fs::write(dir.join("Mod").join("A.arc"), b"mine").unwrap();
        let xml = |regions: &str| {
            format!(
                "<wiidisc version=\"1\"><id game=\"SB4\">{regions}</id><options><section name=\"s\"><option name=\"o\"><choice name=\"c\"><patch id=\"p\"/></choice></option></section></options>\
                 <patch id=\"p\"><file disc=\"/StageData/A.arc\" external=\"/Mod/A.arc\"/></patch></wiidisc>"
            )
        };
        let files = vec!["StageData/A.arc".to_string()];
        let mods = vec![dir.clone()];
        // For the North American and European versions: applied on those, not on the Japanese.
        std::fs::write(dir.join("riivolution").join("m.xml"), xml("<region type=\"E\"/><region type=\"P\"/>")).unwrap();
        assert_eq!(apply(&mods, "SB4E01", &files).replacements.len(), 1);
        assert_eq!(apply(&mods, "SB4P01", &files).replacements.len(), 1);
        let japan = apply(&mods, "SB4J01", &files);
        assert!(japan.replacements.is_empty() && japan.skipped.iter().any(|s| s.contains("other versions of the game (E, P)")), "{:?}", japan.skipped);
        // With no version named, any.
        std::fs::write(dir.join("riivolution").join("m.xml"), xml("")).unwrap();
        assert_eq!(apply(&mods, "SB4J01", &files).replacements.len(), 1);
        // A file of choices that is far too large is not read at all.
        let mut huge = xml("").into_bytes();
        huge.resize((MOST_XML + 1) as usize, b' ');
        std::fs::write(dir.join("riivolution").join("m.xml"), huge).unwrap();
        let none = apply(&mods, "SB4E01", &files);
        assert!(none.replacements.is_empty() && none.skipped.iter().any(|s| s.contains("larger than 4 MiB")), "{:?}", none.skipped);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn numbers_and_values() {
        assert_eq!(number("0x10"), Some(16));
        assert_eq!(number("12"), Some(12));
        assert_eq!(fill("a/{$x}/{$__gameid}", &[("{$x}".into(), "1".into()), ("{$__gameid}".into(), "SB4".into())]), "a/1/SB4");
    }
}
