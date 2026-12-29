//! Writes every texture in the game's files as a PNG, named as a texture pack in the Dolphin
//! emulator's format must name its file for it (`sb4_hd::dolphin`), for people who make such
//! packs: a picture painted over one of these and put in a pack folder under the same name
//! takes the texture's place in the game.
//!
//! The game's own option (Dump textures) writes the textures it shows as it shows them, under
//! the names it then knows them by; this writes all of them at once, without playing. A
//! texture's name says whether the game samples it with a mipmap filter (`_m`), which is the
//! game's choice as it draws: here it is the filter the file that stores the texture names for
//! it, which is what the game sets (a model may store smaller levels and sample the largest
//! alone). Some textures are stored in several files that sample them differently, and the
//! game knows them by both names: those are written under both.
//!
//! The pictures are game data. They are written where the player says, and never inside a git
//! repository unless the folder is ignored there.

use crate::scan::{self, Found};
use sb4_gx::texture::{PaintedMips, decode_level, level_size};
use sb4_hd::dolphin::{self, TextureName};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// How the game's files sample a texture: `plain`, somewhere without a mipmap filter; `mipped`,
/// somewhere with one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sampled {
    pub plain: bool,
    pub mipped: bool,
}

/// How each texture of `stored` (see [`scan::textures`]) is sampled, by its key.
pub fn sampled(stored: &[(sb4_assets::textures::GameTexture, bool)]) -> HashMap<u64, Sampled> {
    let mut by_key: HashMap<u64, Sampled> = HashMap::new();
    for (texture, mip_filter) in stored {
        let entry = by_key.entry(scan::key_of(texture)).or_default();
        entry.plain |= !mip_filter;
        entry.mipped |= *mip_filter;
    }
    by_key
}

/// The name a pack has for a texture of the game's files sampled with a mipmap filter or
/// without; `None` for one whose bytes or palette are not all there.
pub fn name_of(found: &Found, mipmapped: bool) -> Option<TextureName> {
    let t = &found.texture;
    let size = level_size(t.format, t.width, t.height) as usize;
    let base = t.data.get(..size)?;
    let palette = t.palette.as_ref().map_or(&[][..], |p| p.entries.as_slice());
    dolphin::texture_name(t.format, t.width, t.height, mipmapped, base, palette)
}

/// A texture's levels decoded, back to back, and whether its smaller levels are painted.
fn decode(found: &Found) -> (Vec<u8>, bool) {
    let t = &found.texture;
    let (palette, palette_format) = t.palette.as_ref().map_or((&[][..], 0), |p| (p.entries.as_slice(), p.format));
    let mut rgba = Vec::new();
    let mut at = 0usize;
    for level in 0..t.levels.max(1) {
        let (w, h) = ((t.width >> level).max(1), (t.height >> level).max(1));
        let size = level_size(t.format, w, h) as usize;
        decode_level(t.format, w, h, t.data.get(at..at + size).unwrap_or(&[]), palette, palette_format, &mut rgba);
        at += size;
    }
    let painted = PaintedMips::of(&rgba, t.width, t.height, t.levels).any();
    (rgba, painted)
}

/// The folder of the git repository `dir` is inside of, if it is in one and not ignored there.
fn tracked_by_git(dir: &Path) -> Option<PathBuf> {
    let dir = std::path::absolute(dir).ok()?;
    let repository = dir.ancestors().find(|a| a.join(".git").exists())?.to_path_buf();
    // A rule for folders only (`texture-dump/`) does not match a folder that is not there
    // yet, unless the path is given as one: with the stroke at its end.
    let mut as_folder = dir.clone().into_os_string();
    as_folder.push("/");
    let ignored = [dir.into_os_string(), as_folder].into_iter().any(|path| {
        std::process::Command::new("git").arg("-C").arg(&repository).args(["check-ignore", "-q", "--"]).arg(path).status().is_ok_and(|status| status.success())
    });
    (!ignored).then_some(repository)
}

/// What an export did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Exported {
    pub textures: usize,
    pub written: usize,
    pub there_already: usize,
    pub failed: usize,
}

/// Writes the textures of `found` whose file or name contains one of `only` (all of them when
/// it is empty) to `out`, and `index.tsv` listing each file with where the texture is stored
/// (kept in order of file name; lines of earlier exports into the same folder stay).
/// `sampled` says how the game's files sample each texture (see [`sampled`]): one sampled both
/// with a mipmap filter and without is written under both names. A file that is there already
/// is left alone.
pub fn export(found: &[Found], sampled: &HashMap<u64, Sampled>, out: &Path, only: &[String]) -> Result<Exported, String> {
    if let Some(repository) = tracked_by_git(out) {
        return Err(format!(
            "{} is inside the repository at {} and not ignored there: the game's textures are game data, choose a folder outside it",
            out.display(),
            repository.display()
        ));
    }
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let wanted: Vec<&Found> = found
        .iter()
        .filter(|f| {
            let place = format!("{}|{}", f.texture.source, f.texture.name).to_ascii_lowercase();
            only.is_empty() || only.iter().any(|text| place.contains(&text.to_ascii_lowercase()))
        })
        .collect();
    let (written, there, failed) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    // Two textures can have one name (paletted ones that differ in entries they do not use):
    // each file is one thread's to write.
    let claimed: std::sync::Mutex<std::collections::HashSet<String>> = std::sync::Mutex::new(std::collections::HashSet::new());
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(16);
    let lines: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = wanted
            .chunks(wanted.len().div_ceil(threads).max(1))
            .map(|part| {
                let (written, there, failed, claimed) = (&written, &there, &failed, &claimed);
                s.spawn(move || {
                    let mut lines = Vec::new();
                    for f in part {
                        let t = &f.texture;
                        let Some(name) = name_of(f, true) else {
                            failed.fetch_add(1, Ordering::Relaxed);
                            continue;
                        };
                        // A texture nothing is known about is taken as sampled the way it is stored.
                        let how = sampled.get(&f.key).copied().unwrap_or(Sampled { plain: t.levels <= 1, mipped: t.levels > 1 });
                        let (rgba, painted) = decode(f);
                        // Each file: the level it shows, and its name.
                        let mut files: Vec<(u32, String)> = Vec::new();
                        if how.mipped {
                            // Smaller levels are only told apart where the sampler reaches them.
                            files.extend((0..if painted { t.levels.max(1) } else { 1 }).map(|level| (level, name.dump_file(level, painted))));
                        }
                        if how.plain {
                            // Sampled without a mipmap filter: the largest level alone.
                            files.push((0, TextureName { mipmapped: false, ..name.clone() }.dump_file(0, false)));
                        }
                        let mut starts = vec![0usize];
                        for level in 0..t.levels.max(1) {
                            starts.push(starts[level as usize] + ((t.width >> level).max(1) * (t.height >> level).max(1) * 4) as usize);
                        }
                        for (level, file) in files {
                            if !claimed.lock().is_ok_and(|mut claimed| claimed.insert(file.clone())) {
                                continue;
                            }
                            let (w, h) = ((t.width >> level).max(1), (t.height >> level).max(1));
                            let Some(texels) = rgba.get(starts[level as usize]..starts[level as usize + 1]) else { continue };
                            let path = out.join(&file);
                            if path.is_file() {
                                there.fetch_add(1, Ordering::Relaxed);
                            } else if let Err(e) = sb4_hd::community::write_png(&path, w, h, texels) {
                                if failed.fetch_add(1, Ordering::Relaxed) == 0 {
                                    eprintln!("could not write {}: {e}", path.display());
                                }
                            } else {
                                written.fetch_add(1, Ordering::Relaxed);
                            }
                            if level == 0 {
                                lines.push(format!("{file}\t{}\t{}\t{}|{}\t{}", t.format, t.levels, t.source, t.name, f.uses.len()));
                            }
                        }
                    }
                    lines
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_else(|stopped| std::panic::resume_unwind(stopped))).collect()
    });
    // The index lists every file the folder has been given, by this export and those before
    // it: an export of some textures only adds its lines to the ones already there.
    const HEADING: &str = "file\tformat\tlevels\tstored in\tplaces";
    let index_path = out.join("index.tsv");
    let mut by_file: std::collections::BTreeMap<String, String> = std::fs::read_to_string(&index_path)
        .unwrap_or_default()
        .lines()
        .filter(|line| *line != HEADING && !line.is_empty())
        .filter_map(|line| Some((line.split_once('\t')?.0.to_string(), line.to_string())))
        .collect();
    by_file.extend(lines.into_iter().filter_map(|line| Some((line.split_once('\t')?.0.to_string(), line))));
    let mut index = String::from(HEADING);
    index.push('\n');
    for line in by_file.values() {
        index.push_str(line);
        index.push('\n');
    }
    std::fs::write(&index_path, index).map_err(|e| e.to_string())?;
    Ok(Exported {
        textures: wanted.len(),
        written: written.load(Ordering::Relaxed),
        there_already: there.load(Ordering::Relaxed),
        failed: failed.load(Ordering::Relaxed),
    })
}

/// `sb4-hd-pack export <game-folder> <out-folder> [--only <text,...>]`.
pub fn command(args: &[String]) -> Result<(), String> {
    let [_, game, out, rest @ ..] = args else { return Err(crate::USAGE.into()) };
    let only: Vec<String> = match rest {
        [] => Vec::new(),
        [flag, texts] if flag == "--only" => texts.split(',').map(str::to_string).collect(),
        _ => return Err(crate::USAGE.into()),
    };
    let root = scan::game_root(Path::new(game)).ok_or("no game files (sys/main.dol and files/) there")?;
    let stored = scan::textures(&root);
    let sampled = sampled(&stored);
    let found = scan::distinct(stored.into_iter().map(|(texture, _)| texture).collect());
    let done = export(&found, &sampled, Path::new(out), &only)?;
    eprintln!(
        "{} textures: {} files written to {}, {} there already{}",
        done.textures,
        done.written,
        out,
        done.there_already,
        if done.failed > 0 { format!(", {} could not be written", done.failed) } else { String::new() }
    );
    if done.failed > 0 { Err("some textures could not be written".into()) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_assets::textures::{GameTexture, Wrap};

    fn found(name: &str, format: u32, levels: u32, data: Vec<u8>) -> Found {
        let texture = GameTexture {
            source: "ObjectData/Test.arc:Test.bdl".into(),
            name: name.into(),
            format,
            width: 8,
            height: 8,
            levels,
            wrap_s: Wrap::Repeat,
            wrap_t: Wrap::Repeat,
            data,
            palette: None,
        };
        Found { key: scan::key_of(&texture), texture, uses: vec!["somewhere".into()], others: Vec::new() }
    }

    #[test]
    fn every_texture_is_written_under_the_name_a_pack_needs() {
        let out = std::env::temp_dir().join(format!("sb4-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        // I8 (format 1): 8x8 is 64 bytes, 4x4 one block of 32.
        let plain = found("Plain", 1, 1, vec![40; 64]);
        let mipped = found("Mipped", 1, 2, [vec![40u8; 64], vec![40; 32]].concat());
        let painted = found("Painted", 1, 2, [vec![50u8; 64], vec![250; 32]].concat());
        // One more, stored with a smaller level but sampled without a mipmap filter; and the
        // painted texture is sampled both ways, in different files.
        let unfiltered = found("Unfiltered", 1, 2, [vec![60u8; 64], vec![60; 32]].concat());
        let how = HashMap::from([(painted.key, Sampled { plain: true, mipped: true }), (unfiltered.key, Sampled { plain: true, mipped: false })]);
        let all = [plain, mipped, painted, unfiltered];
        let done = export(&all, &how, &out, &[]).unwrap();
        assert_eq!(done, Exported { textures: 4, written: 6, there_already: 0, failed: 0 });
        let hash = |data: &[u8]| xxhash_of(data);
        // One level stored: not sampled with a mipmap filter. Two: `_m`. The same bytes else.
        let plain_file = format!("tex1_8x8_{:016x}_1.png", hash(&[40; 64]));
        let mipped_file = format!("tex1_8x8_m_{:016x}_1.png", hash(&[40; 64]));
        let painted_file = format!("tex1_8x8_m_{:016x}_1_arb.png", hash(&[50; 64]));
        let painted_mip = format!("tex1_8x8_m_{:016x}_1_arb_mip1.png", hash(&[50; 64]));
        let painted_plain = format!("tex1_8x8_{:016x}_1.png", hash(&[50; 64]));
        let unfiltered_file = format!("tex1_8x8_{:016x}_1.png", hash(&[60; 64]));
        for file in [&plain_file, &mipped_file, &painted_file, &painted_mip, &painted_plain, &unfiltered_file] {
            assert!(out.join(file).is_file(), "{file}");
        }
        assert!(!out.join(format!("tex1_8x8_m_{:016x}_1.png", hash(&[60; 64]))).exists());
        let picture = sb4_hd::community::read_png(&std::fs::read(out.join(&painted_mip)).unwrap()).unwrap();
        assert_eq!((picture.width, picture.height, &picture.levels[0][..4]), (4, 4, &[250u8; 4][..]));
        let index = std::fs::read_to_string(out.join("index.tsv")).unwrap();
        assert!(index.contains(&format!("{painted_file}\t1\t2\tObjectData/Test.arc:Test.bdl|Painted\t1")), "{index}");
        // The game finds these files again under the same names.
        let pack = sb4_hd::community::Pack::scan(&out);
        assert_eq!(pack.len(), 5);
        assert!(all[..3].iter().all(|f| pack.find(&name_of(f, f.texture.levels > 1).unwrap()).is_some()));
        assert!(pack.find(&name_of(&all[3], false).unwrap()).is_some());
        // A second export writes nothing again; one for some textures only looks at those.
        assert_eq!(export(&all, &how, &out, &[]).unwrap(), Exported { textures: 4, written: 0, there_already: 6, failed: 0 });
        assert_eq!(export(&all, &how, &out, &["painted".into()]).unwrap().textures, 1);
        // That export of one texture left the index whole: a line for each of the five
        // largest-level files, under the heading, in order of file name.
        let index = std::fs::read_to_string(out.join("index.tsv")).unwrap();
        let lines: Vec<&str> = index.lines().collect();
        assert_eq!((lines.len(), lines[0]), (6, "file\tformat\tlevels\tstored in\tplaces"));
        assert!(lines[1..].windows(2).all(|pair| pair[0] < pair[1]), "{index}");
        assert!([&plain_file, &mipped_file, &painted_file, &painted_plain, &unfiltered_file].iter().all(|file| lines.iter().any(|line| line.starts_with(file.as_str()))));
        // And an export of some textures into an empty folder lists only those.
        let part = out.join("part");
        assert_eq!(export(&all, &how, &part, &["mipped".into()]).unwrap().written, 1);
        assert_eq!(std::fs::read_to_string(part.join("index.tsv")).unwrap().lines().count(), 2);
        std::fs::remove_dir_all(&out).unwrap();
    }

    fn xxhash_of(data: &[u8]) -> u64 {
        dolphin::texture_name(1, 8, 8, false, data, &[]).unwrap().texture
    }

    #[test]
    fn nothing_is_written_into_a_repository() {
        // This crate's own folder is in the project's repository, and its `src` is not ignored.
        let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("exported-textures");
        if Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().any(|a| a.join(".git").exists()) {
            let refused = export(&[], &HashMap::new(), &inside, &[]);
            assert!(refused.is_err_and(|e| e.contains("game data")));
            assert!(!inside.exists());
        }
        // A folder the repository ignores is fine, there yet or not (`/target` is, of this tool's
        // own build).
        if Path::new(env!("CARGO_MANIFEST_DIR")).join(".git").exists() || Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().any(|a| a.join(".gitignore").is_file() && a.join(".git").exists()) {
            assert_eq!(tracked_by_git(&Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("not-there-yet")), None);
        }
        // A folder outside any repository is fine.
        assert_eq!(tracked_by_git(&std::env::temp_dir().join("sb4-export-outside")), None);
    }
}
