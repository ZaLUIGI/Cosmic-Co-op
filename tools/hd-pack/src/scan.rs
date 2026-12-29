//! Finds every texture in the game's files, once per distinct texture.

use sb4_assets::textures::{GameTexture, textures_and_filters_in};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A distinct texture and every place it is stored.
pub struct Found {
    pub key: u64,
    pub texture: GameTexture,
    pub uses: Vec<String>,
    /// The same largest level stored with other smaller levels than `texture`'s, not just more
    /// or fewer of them: levels painted another way (the two far clouds of Yoshi Star's sky).
    /// Each gets a copy for its painted levels of its own (see `sb4_hd::painted_key`).
    pub others: Vec<GameTexture>,
}

impl Found {
    /// Every way the texture is stored with smaller levels of its own: `texture`, then `others`.
    pub fn stored(&self) -> impl Iterator<Item = &GameTexture> {
        std::iter::once(&self.texture).chain(&self.others)
    }

    /// The keys its copies for painted levels have, if it has any: one for each way it is
    /// stored (see [`Found::stored`]).
    pub fn painted_keys(&self) -> Vec<u64> {
        self.stored().map(|t| sb4_hd::painted_key(self.key, &t.data)).collect()
    }
}

/// Whether `a` and `b` hold the same levels as far as both go: the same texture stored with
/// more levels in one place than in another.
fn same_chain(a: &GameTexture, b: &GameTexture) -> bool {
    a.data.starts_with(&b.data) || b.data.starts_with(&a.data)
}

/// The folder holding `sys/main.dol` and `files/`, given it, its `DATA` child or its `files`.
pub fn game_root(dir: &Path) -> Option<PathBuf> {
    let mut bases = vec![dir.to_path_buf(), dir.join("DATA")];
    if dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("files")) {
        bases.extend(dir.parent().map(Path::to_path_buf));
    }
    bases.into_iter().find(|b| b.join("sys").join("main.dol").is_file() && b.join("files").is_dir())
}

/// The game ID of the disc the files in `root` are of (six letters at the start of
/// `sys/boot.bin`), when there is one.
pub fn game_id(root: &Path) -> Option<String> {
    use std::io::Read;
    let mut id = [0u8; 6];
    std::fs::File::open(root.join("sys").join("boot.bin")).ok()?.read_exact(&mut id).ok()?;
    id.iter().all(|b| b.is_ascii_alphanumeric()).then(|| String::from_utf8_lossy(&id).into_owned())
}

pub fn key_of(t: &GameTexture) -> u64 {
    sb4_hd::texture_key(t.format, t.width, t.height, t.base_level(), t.palette.as_ref().map(|p| (p.format, p.entries.as_slice())))
}

/// `read` of `path`, once more a moment later when it fails: a virus scanner or a backup can hold a
/// file. One that still fails is said, and counted in `unread`.
fn read_or_say<T>(path: &Path, unread: &AtomicUsize, read: impl Fn(&Path) -> std::io::Result<T>) -> Option<T> {
    let again = |_| {
        std::thread::sleep(std::time::Duration::from_millis(250));
        read(path)
    };
    match read(path).or_else(again) {
        Ok(got) => Some(got),
        Err(e) => {
            unread.fetch_add(1, Ordering::Relaxed);
            eprintln!("[hd-pack] {} could not be read ({e}): the textures in it are left out", path.display());
            None
        }
    }
}

fn walk(dir: &Path, root: &Path, unread: &AtomicUsize, out: &mut Vec<(String, PathBuf)>) {
    let Some(entries) = read_or_say(dir, unread, |dir| std::fs::read_dir(dir)) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        if path.is_dir() {
            walk(&path, root, unread, out);
        } else {
            let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            // Audio is the only large kind of file that holds no textures.
            if matches!(ext.as_str(), "aw" | "ast") {
                continue;
            }
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            out.push((rel, path));
        }
    }
}

/// Every distinct texture under `root/files`, in a stable order (by first file, then position).
pub fn scan(root: &Path) -> Vec<Found> {
    scan_and_count(root).0
}

/// [`scan`], and how many files and folders could not be read: with any, these are not all of the
/// game's textures.
pub fn scan_and_count(root: &Path) -> (Vec<Found>, usize) {
    let (textures, unread) = stored(root);
    (distinct(textures.into_iter().map(|(texture, _)| texture).collect()), unread)
}

/// Every texture under `root/files` as it is stored, the same one as often as it is stored, in
/// a stable order (by file, then position), each with whether its file has it sampled with a
/// mipmap filter.
pub fn textures(root: &Path) -> Vec<(GameTexture, bool)> {
    stored(root).0
}

fn stored(root: &Path) -> (Vec<(GameTexture, bool)>, usize) {
    let files_dir = root.join("files");
    let mut files = Vec::new();
    let unread = AtomicUsize::new(0);
    walk(&files_dir, &files_dir, &unread, &mut files);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(32);
    let chunk = files.len().div_ceil(threads).max(1);
    let unread = &unread;
    let per_file: Vec<Vec<(GameTexture, bool)>> = std::thread::scope(|s| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .map(|(rel, path)| read_or_say(path, unread, |path| std::fs::read(path)).map(|bytes| textures_and_filters_in(rel, bytes)).unwrap_or_default())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        // (A thread that stopped stops the scan: taken for an empty list, its share of the game's
        // files went missing from the pack with nothing said, and the pack was told whole.)
        handles.into_iter().flat_map(|h| h.join().unwrap_or_else(|stopped| std::panic::resume_unwind(stopped))).collect()
    });
    (per_file.into_iter().flatten().collect(), unread.load(Ordering::Relaxed))
}

/// The distinct ones of `textures`, each with every place it is stored, in the order they come.
pub fn distinct(textures: Vec<GameTexture>) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    let mut index: HashMap<u64, usize> = HashMap::new();
    for t in textures {
        let key = key_of(&t);
        let place = format!("{} ({})", t.source, t.name);
        match index.get(&key) {
            Some(&i) => {
                let f = &mut found[i];
                f.uses.push(place);
                if !same_chain(&t, &f.texture) {
                    // Levels of its own: kept beside, once.
                    if !f.others.iter().any(|o| same_chain(o, &t)) {
                        f.others.push(t);
                    } else if let Some(o) = f.others.iter_mut().find(|o| same_chain(o, &t) && t.levels > o.levels) {
                        *o = t;
                    }
                } else if t.levels > f.texture.levels {
                    // Keep the copy with the most mip levels: the pack follows its chain.
                    f.texture = t;
                }
            }
            None => {
                index.insert(key, found.len());
                found.push(Found { key, texture: t, uses: vec![place], others: Vec::new() });
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_assets::textures::Wrap;

    fn texture(name: &str, levels: u32, data: Vec<u8>) -> GameTexture {
        GameTexture { source: format!("ObjectData/{name}.arc:{name}.bdl"), name: name.into(), format: 1, width: 8, height: 4, levels, wrap_s: Wrap::Repeat, wrap_t: Wrap::Repeat, data, palette: None }
    }

    /// One largest level stored with its smaller levels painted two ways, and with none: one
    /// texture, kept both painted ways.
    #[test]
    fn a_largest_level_with_smaller_levels_painted_two_ways_is_kept_both_ways() {
        let base = vec![7u8; 32];
        let near = texture("Near", 2, [base.clone(), vec![1; 32]].concat());
        let far = texture("Far", 2, [base.clone(), vec![9; 32]].concat());
        let alone = texture("Alone", 1, base.clone());
        let found = distinct(vec![near.clone(), far.clone(), alone, far.clone()]);
        assert_eq!(found.len(), 1);
        let f = &found[0];
        assert_eq!((f.uses.len(), &f.texture, &f.others[..]), (4, &near, &[far.clone()][..]));
        let keys = f.painted_keys();
        assert_eq!(keys, [sb4_hd::painted_key(f.key, &near.data), sb4_hd::painted_key(f.key, &far.data)]);
        assert_ne!(keys[0], keys[1]);
        // Stored first with fewer levels, the one with more is kept.
        let found = distinct(vec![texture("Alone", 1, base), near.clone()]);
        assert_eq!((&found[0].texture, found[0].others.len()), (&near, 0));
    }
}
