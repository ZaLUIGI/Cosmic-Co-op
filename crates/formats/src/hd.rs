//! The HD texture pack's copies of the game's pictures. When `sb4 build` has made the pack, the
//! launcher draws these in place of the pictures they were made from; layouts keep the
//! original sizes, so only the sharpness changes.

use super::gxtex;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// A finished pack: its folder and the keys of the textures it has copies of.
struct Pack {
    dir: PathBuf,
    keys: HashSet<u64>,
}

impl Pack {
    /// The finished pack in `dir`; `None` when there is none.
    fn open(dir: &Path) -> Option<Pack> {
        if !sb4_hd::is_complete(dir) {
            return None;
        }
        let keys = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter_map(|e| {
                let name = e.file_name();
                let hex = name.to_str()?.strip_suffix(".dds")?;
                (hex.len() == 16).then(|| u64::from_str_radix(hex, 16).ok()).flatten()
            })
            .collect();
        Some(Pack { dir: dir.to_path_buf(), keys })
    }

    fn copy_of(&self, format: u32, width: u32, height: u32, pixels: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
        // The pack keys paletted textures by their palettes, and the game has none.
        if gxtex::is_indexed(format) {
            return None;
        }
        let base = pixels.get(..gxtex::encoded_size(format, width, height)?)?;
        let key = sb4_hd::texture_key(format, width, height, base, None);
        if !self.keys.contains(&key) {
            return None;
        }
        let texture = sb4_hd::dds::read(&std::fs::read(self.dir.join(sb4_hd::file_name(key))).ok()?)?;
        if (texture.width, texture.height) != (width * sb4_hd::SCALE, height * sb4_hd::SCALE) {
            return None;
        }
        let rgba = sb4_hd::dds::level_rgba(&texture, 0)?;
        Some((texture.width, texture.height, rgba))
    }
}

/// The pack the launcher draws from; set before the game's pictures are read.
static PACK: RwLock<Option<Pack>> = RwLock::new(None);

/// Draws copies from the finished pack in `dir`, or, with `None`, the game's own pictures.
pub fn use_pack(dir: Option<&Path>) {
    let pack = dir.and_then(Pack::open);
    if let Ok(mut slot) = PACK.write() {
        *slot = pack;
    }
}

thread_local! {
    /// A pack (or none) for this thread alone, in place of the process's (see [`with_pack`]).
    static THREAD_PACK: RefCell<Option<Option<Pack>>> = const { RefCell::new(None) };
}

/// Runs `read` with the pictures this thread decodes drawing copies from the finished pack in
/// `dir` (or, with `None`, from no pack), whatever [`use_pack`] chose for the process. The game
/// reads the launcher's pictures this way without its own textures taking copies too.
pub fn with_pack<R>(dir: Option<&Path>, read: impl FnOnce() -> R) -> R {
    let before = THREAD_PACK.with(|slot| slot.replace(Some(dir.and_then(Pack::open))));
    let out = read();
    THREAD_PACK.with(|slot| *slot.borrow_mut() = before);
    out
}

/// The pack's copy of a texture stored as `pixels` (its largest level first): RGBA,
/// [`sb4_hd::SCALE`] times the size on each side. `None` when the pack has none.
pub fn copy_of(format: u32, width: u32, height: u32, pixels: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let local = THREAD_PACK.with(|slot| {
        slot.borrow().as_ref().map(|pack| pack.as_ref().and_then(|p| p.copy_of(format, width, height, pixels)))
    });
    match local {
        Some(copy) => copy,
        None => PACK.read().ok()?.as_ref()?.copy_of(format, width, height, pixels),
    }
}

/// An RGBA picture at half the size on each side (sides rounded down), each texel the average
/// of four, their colours weighted by how opaque they are.
pub fn half(width: u32, height: u32, rgba: &[u8]) -> (u32, u32, Vec<u8>) {
    let (w, h) = ((width / 2).max(1), (height / 2).max(1));
    let at = |x: u32, y: u32| (y.min(height - 1) * width + x.min(width - 1)) as usize * 4;
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let quad = [at(2 * x, 2 * y), at(2 * x + 1, 2 * y), at(2 * x, 2 * y + 1), at(2 * x + 1, 2 * y + 1)];
            let alpha: u32 = quad.iter().map(|&i| rgba[i + 3] as u32).sum();
            for c in 0..3 {
                let value = if alpha == 0 {
                    quad.iter().map(|&i| rgba[i + c] as u32).sum::<u32>().div_ceil(4)
                } else {
                    let weighted: u32 = quad.iter().map(|&i| rgba[i + c] as u32 * rgba[i + 3] as u32).sum();
                    (weighted + alpha / 2) / alpha
                };
                out.push(value as u8);
            }
            out.push(((alpha + 2) / 4) as u8);
        }
    }
    (w, h, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_hd::dds::{Format, Texture};

    #[test]
    fn halving_weights_colour_by_alpha() {
        // A clear red texel next to three opaque blue ones: the clear one adds no red.
        let mut rgba = vec![0u8; 2 * 2 * 4];
        rgba[..4].copy_from_slice(&[255, 0, 0, 0]);
        for px in rgba[4..].chunks_exact_mut(4) {
            px.copy_from_slice(&[0, 0, 255, 255]);
        }
        assert_eq!(half(2, 2, &rgba), (1, 1, vec![0, 0, 255, 191]));
    }

    #[test]
    fn copies_come_from_the_pack() {
        // An 8x8 I8 texture (two 8x4 blocks) and a pack holding a 32x32 copy of it.
        let pixels: Vec<u8> = (0..64).collect();
        let key = sb4_hd::texture_key(gxtex::I8, 8, 8, &pixels, None);
        let dir = std::env::temp_dir().join(format!("sb4-launcher-hd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let copy = Texture { format: Format::Rgba8, width: 32, height: 32, levels: vec![vec![7; 32 * 32 * 4]] };
        std::fs::write(dir.join(sb4_hd::file_name(key)), sb4_hd::dds::write(&copy)).unwrap();
        let manifest = sb4_hd::Manifest { version: sb4_hd::PACK_VERSION, model: "test".into(), textures: 1, versions: Vec::new() };
        std::fs::write(dir.join(sb4_hd::MANIFEST), manifest.to_text()).unwrap();

        // The pack is opened directly: the launcher-wide one is shared with other tests.
        let pack = Pack::open(&dir).expect("a finished pack");
        assert_eq!(pack.keys.len(), 1);
        assert_eq!(pack.copy_of(gxtex::I8, 8, 8, &pixels), Some((32, 32, vec![7; 32 * 32 * 4])));
        assert_eq!(pack.copy_of(gxtex::I8, 8, 8, &[0; 64]), None, "other bytes, no copy");
        // A thread can read from the pack, or from none, whatever the process's choice is.
        assert_eq!(with_pack(Some(&dir), || copy_of(gxtex::I8, 8, 8, &pixels)), Some((32, 32, vec![7; 32 * 32 * 4])));
        assert_eq!(with_pack(None, || copy_of(gxtex::I8, 8, 8, &pixels)), None);
        assert_eq!(
            with_pack(None, || with_pack(Some(&dir), || copy_of(gxtex::I8, 8, 8, &pixels)).is_some() && copy_of(gxtex::I8, 8, 8, &pixels).is_none()),
            true,
            "the choice is put back afterwards"
        );
        std::fs::remove_file(dir.join(sb4_hd::MANIFEST)).unwrap();
        assert!(Pack::open(&dir).is_none(), "no manifest, no pack");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
