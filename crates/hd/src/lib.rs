//! The HD texture pack: how a game texture is named in it, and the files it is stored as.
//!
//! The pack holds an upscaled copy of textures from the player's own game files, built by
//! `sb4 hd-pack`. Each copy is found by a key computed from the original texture exactly as the
//! console's GPU reads it (format, size and the bytes of its largest level), so the game and the
//! launcher find it wherever the texture sits in memory or on disc.
//!
//! Each texture is one DDS file named `<key as 16 hex digits>.dds`, holding BC7 blocks (or plain
//! RGBA8) with a full chain of mip levels.
#![forbid(unsafe_code)]

pub mod choices;
pub mod community;
pub mod dds;
pub mod dolphin;
pub mod dump;
pub mod manage;
pub mod materials;

/// Driver reset messages from Vulkan and wgpu, as seen by setup and the launcher.
/// A caller handling many lines can pass a lowercased line without another copy.
pub fn device_lost(message: &str) -> bool {
    let lowercase;
    let line = if message.bytes().any(|b| b.is_ascii_uppercase()) {
        lowercase = message.to_ascii_lowercase();
        &lowercase
    } else {
        message
    };
    ["device is lost", "device has been lost", "device was lost", "device lost", "devicelost", "device_lost", "device is poisoned",
     "driver timed out", "driver timeout", "device_removed", "device_hung"]
        .iter().any(|said| line.contains(said))
}

#[test]
fn vulkan_and_wgpu_driver_resets_are_recognized() {
    for line in ["Vulkan: The logical device has been lost", "ERROR_DEVICE_LOST", "DeviceLost", "Device is lost", "device was lost", "The device is poisoned",
                 "The graphics driver timed out", "AMD driver timeout", "DXGI_ERROR_DEVICE_REMOVED", "DXGI_ERROR_DEVICE_HUNG"] {
        assert!(device_lost(line), "{line}");
    }
    for line in ["[hd-pack] 4/10 textures", "No space left on device", "out of device memory"] {
        assert!(!device_lost(line), "{line}");
    }
}

use std::path::{Path, PathBuf};

/// The pack's own layout version; a pack built with a different one is rebuilt.
/// 2: mip chains no longer than the texture's size allows.
/// 3: copies kept true to the originals' colours and grain; the original's own levels from its
///    size down; copies the network redrew left out.
pub const PACK_VERSION: u32 = 3;

/// The key of a texture's other copy, for when its mip levels are painted (ones that are not
/// smaller copies of the largest: clouds that thin out with distance, cracks that fade). That
/// copy has the game's own levels, each four times the size of the game's level and showing
/// what that level shows, where the usual copy has two levels more than the game's at the top.
/// The same largest level is stored with painted levels in one file of the game and without
/// in another, so a pack holds both copies of such a texture, and the game asks for the one
/// that fits what it is drawing. It is stored with levels painted two ways too (the two far
/// clouds of Yoshi Star's sky, one of them much brighter far off), so this key goes by every
/// level: `key` is the texture's ([`texture_key`]), `levels` the bytes of all its levels as
/// the GPU reads them, largest first. (A pack from before these copies has none, and such
/// textures keep their originals, as they did.)
pub fn painted_key(key: u64, levels: &[u8]) -> u64 {
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    h.update(b"sb4-hd-painted");
    h.update(&key.to_le_bytes());
    h.update(levels);
    h.digest()
}

/// Each side of a texture is this many times larger in the pack.
pub const SCALE: u32 = 4;

/// Levels of detail the larger copy adds at the top of the mip chain (log2 of [`SCALE`]).
pub const EXTRA_LEVELS: u32 = 2;

/// How many mip levels a texture of this size can have, down to 1x1.
pub fn mip_chain_length(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

/// The key a texture is stored under: a 64-bit XXH3 hash of its format, size, the bytes of its
/// largest level and, for paletted formats, the palette's format and entries.
pub fn texture_key(format: u32, width: u32, height: u32, base_level: &[u8], palette: Option<(u32, &[u8])>) -> u64 {
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    h.update(b"sb4-hd-texture");
    h.update(&format.to_le_bytes());
    h.update(&width.to_le_bytes());
    h.update(&height.to_le_bytes());
    if let Some((palette_format, entries)) = palette {
        h.update(&palette_format.to_le_bytes());
        h.update(&(entries.len() as u32).to_le_bytes());
        h.update(entries);
    }
    h.update(base_level);
    h.digest()
}

/// The file a texture's copy is stored in, inside the pack folder.
pub fn file_name(key: u64) -> String {
    format!("{key:016x}.dds")
}

/// The manifest file the pack builder writes last; a pack folder without it is incomplete.
pub const MANIFEST: &str = "pack.toml";

/// The file in which the pack builder notes how a pack was built (the layout, recipe, models
/// and settings), to tell whether a pack is up to date. A folder with it is a pack finished or
/// begun.
pub const BUILD_NOTE: &str = "build.txt";

/// The line [`BUILD_NOTE`] has when the pack was built with copies for painted mip levels
/// (see [`painted_key`]), which the builder makes unless [`painted_switch`] is off. (A pack
/// whose painted copies went by the largest level alone said `painted = true`, and is built
/// again.)
pub const PAINTED_NOTE: &str = "painted = every level";

/// Whether the pack builder makes copies for painted mip levels and the game shows them: yes,
/// unless `SB4_PAINTED_HD` is `0`, for comparing without them (a pack built that way is
/// another pack, built anew).
pub fn painted_switch() -> bool {
    std::env::var_os("SB4_PAINTED_HD").is_none_or(|v| v != "0")
}

/// Whether the pack in `pack` was built with copies for painted mip levels, as its
/// [`BUILD_NOTE`] says.
pub fn has_painted_copies(pack: &Path) -> bool {
    std::fs::read_to_string(pack.join(BUILD_NOTE)).is_ok_and(|text| text.lines().any(|line| line.trim() == PAINTED_NOTE))
}

/// Where the pack lives for a checkout: `<checkout>/hd/pack`.
pub fn pack_dir_in_checkout(checkout: &Path) -> PathBuf {
    checkout.join("hd").join("pack")
}

/// Where the upscaler kits `sb4 build` fetches live for a checkout: `<checkout>/hd/kits`, each
/// in its own folder named by its id.
pub fn kits_dir_in_checkout(checkout: &Path) -> PathBuf {
    checkout.join("hd").join("kits")
}

/// The file the kit fetcher writes last into a kit's folder; a kit folder without it is
/// incomplete.
pub const KIT_STAMP: &str = "kit.txt";

/// Whether the kit `id` was fetched whole into `kits`.
pub fn kit_fetched(kits: &Path, id: &str) -> bool {
    kits.join(id).join(KIT_STAMP).is_file()
}

/// The program of kit `id`'s frame generation, in the kit's folder: AMD FSR 3's (beside the
/// FidelityFX loader) and NVIDIA DLSS's (a Streamline plug-in). None for a kit without one.
pub fn frame_generation_program(id: &str) -> Option<&'static str> {
    match id {
        "fsr" => Some("amd_fidelityfx_framegeneration_vk.dll"),
        "dlss" => Some("sl.dlss_g.dll"),
        _ => None,
    }
}

/// Linux: the FSR kit's library, FidelityFX's API with the FSR 3.1 upscaler built from AMD's
/// open-source SDK (the kits are otherwise Windows programs).
pub const FSR_LINUX_LIBRARY: &str = "libamd_fidelityfx_vk.so";

/// A locally supplied FidelityFX SDK 2.x Vulkan kit. The loader and its
/// upscaler must both be present. A bare provider is not a loader. Use a
/// separate folder so setting up the legacy kit never mixes the two ABIs.
pub fn modular_fsr(kits: &Path) -> Option<PathBuf> {
    if let Some(loader) = fsr_pair(&kits.join("fsr/sdk2")) {
        return Some(loader);
    }
    // Check only a known installation or checkout, never the working directory.
    let root = kits.parent()?.parent()?;
    if !kits.ends_with("hd/kits") || !root.is_absolute() {
        return None;
    }
    let release = root.join("game/target/release");
    [root, release.as_path()].into_iter()
        .filter(|dir| dir.join("sb4-game").is_file())
        .find_map(fsr_pair)
}

fn fsr_pair(dir: &Path) -> Option<PathBuf> {
    let first = |names: [&str; 2]| names.into_iter().map(|name| dir.join(name)).find(|file| file.is_file());
    first(["amd_fidelityfx_upscaler_vk.so", "libamd_fidelityfx_upscaler_vk.so"])?;
    first(["libamd_fidelityfx_loader_vk.so", "amd_fidelityfx_loader_vk.so"])
}

/// Linux (x86-64): the DLSS kit's program, DLSS super resolution's library from NVIDIA's DLSS
/// SDK, which the NVIDIA driver's NGX loads (Ray Reconstruction's lies beside it).
pub const DLSS_LINUX_LIBRARY: &str = "libnvidia-ngx-dlss.so.310.9.16";

/// Whether kit `id`'s upscaler can run here: on Windows, the kit fetched whole; on Linux, FSR's
/// kit with its Linux library, and on x86-64 DLSS's with its Linux library; nowhere else.
pub fn upscaler_usable(kits: &Path, id: &str) -> bool {
    if cfg!(windows) {
        kit_fetched(kits, id)
    } else if cfg!(target_os = "linux") {
        let library = match id {
            "fsr" if modular_fsr(kits).is_some() => return true,
            "fsr" => FSR_LINUX_LIBRARY,
            "dlss" if cfg!(target_arch = "x86_64") => DLSS_LINUX_LIBRARY,
            _ => return false,
        };
        kit_fetched(kits, id) && kits.join(id).join(library).is_file()
    } else {
        false
    }
}

/// Whether the kit `id` was fetched whole with its frame generation.
pub fn frame_generation_fetched(kits: &Path, id: &str) -> bool {
    kit_fetched(kits, id) && frame_generation_program(id).is_some_and(|program| kits.join(id).join(program).is_file())
}

/// The game ID of the version the textures were first made from, which a pack made before the
/// manifest named its versions is taken to be made for: they were all made from the North
/// American disc.
pub const FIRST_VERSION: &str = "SB4E01";

/// The game IDs of the versions the game is made for (North America, Europe, Japan, Asia): the
/// folders a texture pack in Dolphin's layout has for them. A test in the launcher says they are
/// the settings' own.
pub const GAME_IDS: [&str; 4] = ["SB4E01", "SB4P01", "SB4J01", "SB4W01"];

/// What a finished pack says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: u32,
    /// The upscaling model it was built with.
    pub model: String,
    pub textures: usize,
    /// The game IDs of the versions whose own textures it was made for, in the order they were
    /// added (see [`Manifest::made_for`]). Empty in a manifest that does not say.
    pub versions: Vec<String>,
}

impl Manifest {
    pub fn to_text(&self) -> String {
        let versions = if self.versions.is_empty() { String::new() } else { format!("versions = \"{}\"\n", self.versions.join(" ")) };
        format!(
            "# HD texture pack, built by sb4-hd-pack from the game's own textures.\nversion = {}\nmodel = \"{}\"\ntextures = {}\n{versions}",
            self.version, self.model, self.textures
        )
    }

    pub fn parse(text: &str) -> Option<Manifest> {
        let mut version = None;
        let mut model = None;
        let mut textures = None;
        let mut versions = Vec::new();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "version" => version = value.parse().ok(),
                "model" => model = Some(value.trim_matches('"').to_string()),
                "textures" => textures = value.parse().ok(),
                "versions" => versions = value.trim_matches('"').split_whitespace().map(str::to_string).collect(),
                _ => {}
            }
        }
        Some(Manifest { version: version?, model: model?, textures: textures?, versions })
    }

    /// The versions the pack was made for: those the manifest names, else (a pack of recipe 8 or
    /// older) the North American one alone.
    pub fn made_for(&self) -> Vec<String> {
        if self.versions.is_empty() { vec![FIRST_VERSION.to_string()] } else { self.versions.clone() }
    }

    /// Whether the pack was made for the version with this game ID.
    pub fn is_made_for(&self, game_id: &str) -> bool {
        self.made_for().iter().any(|id| id == game_id)
    }

    /// The manifest with `game_id` added to the versions it was made for (kept as they were when
    /// it is there already; a manifest that did not say starts from the North American one).
    pub fn with_version(mut self, game_id: &str) -> Manifest {
        self.versions = self.made_for();
        if !self.versions.iter().any(|id| id == game_id) {
            self.versions.push(game_id.to_string());
        }
        self
    }
}

/// The manifest of a finished pack of this layout version; `None` when the folder holds no
/// finished pack, or one built for another version.
pub fn read_manifest(pack: &Path) -> Option<Manifest> {
    let manifest = Manifest::parse(&std::fs::read_to_string(pack.join(MANIFEST)).ok()?)?;
    (manifest.version == PACK_VERSION).then_some(manifest)
}

/// Whether a folder holds a finished pack of this layout version.
pub fn is_complete(pack: &Path) -> bool {
    read_manifest(pack).is_some()
}

/// A folder beside the pack's, named like it with `.<suffix>` added: `next` is where a pack that
/// is to replace a finished one is built, so the finished one stays in use meanwhile.
pub fn sibling(pack: &Path, suffix: &str) -> PathBuf {
    let mut name = pack.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    pack.with_file_name(name)
}

/// Whether a pack has been finished or begun in this checkout: a finished `hd/pack`, or the
/// builder's `build.txt` in it or in the `hd/pack.next` a replacement is built in. The
/// launcher's updater asks this, so that a pack whose building broke off is finished by the next
/// update instead of being left out for ever.
pub fn is_wanted(checkout: &Path) -> bool {
    let pack = pack_dir_in_checkout(checkout);
    is_complete(&pack) || [pack.clone(), sibling(&pack, "next")].iter().any(|dir| dir.join(BUILD_NOTE).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_begun_or_finished_is_wanted() {
        let checkout = std::env::temp_dir().join(format!("sb4-hd-wanted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&checkout);
        let pack = pack_dir_in_checkout(&checkout);
        assert!(!is_wanted(&checkout), "no pack at all");
        assert_eq!(sibling(&pack, "next"), checkout.join("hd").join("pack.next"));
        // A folder with something else in it is not a pack.
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join("notes.txt"), b"x").unwrap();
        assert!(!is_wanted(&checkout));
        // Begun in `hd/pack`, or in `hd/pack.next`.
        std::fs::write(pack.join(BUILD_NOTE), b"x").unwrap();
        assert!(is_wanted(&checkout));
        std::fs::remove_file(pack.join(BUILD_NOTE)).unwrap();
        let next = sibling(&pack, "next");
        std::fs::create_dir_all(&next).unwrap();
        std::fs::write(next.join(BUILD_NOTE), b"x").unwrap();
        assert!(is_wanted(&checkout));
        std::fs::remove_file(next.join(BUILD_NOTE)).unwrap();
        assert!(!is_wanted(&checkout));
        // Finished: its manifest, of this layout.
        let manifest = Manifest { version: PACK_VERSION, model: "m".into(), textures: 1, versions: Vec::new() };
        std::fs::write(pack.join(MANIFEST), manifest.to_text()).unwrap();
        assert!(is_wanted(&checkout));
        let _ = std::fs::remove_dir_all(&checkout);
    }

    #[test]
    fn modular_libraries_can_live_beside_the_built_game_only_as_a_pair() {
        let root = std::env::temp_dir().join(format!("sb4-adjacent-fsr-{}", std::process::id()));
        let kits = kits_dir_in_checkout(&root);
        let release = root.join("game/target/release");
        std::fs::create_dir_all(&release).unwrap();
        let loader = release.join("libamd_fidelityfx_loader_vk.so");
        std::fs::write(&loader, []).unwrap();
        std::fs::write(root.join("libamd_fidelityfx_upscaler_vk.so"), []).unwrap();
        std::fs::write(release.join("sb4-game"), []).unwrap();
        assert!(modular_fsr(&kits).is_none());
        std::fs::write(release.join("libamd_fidelityfx_upscaler_vk.so"), []).unwrap();
        assert_eq!(modular_fsr(&kits), Some(loader));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_modular_fsr_kit_needs_both_libraries_in_its_own_folder() {
        let kits = std::env::temp_dir().join(format!("sb4-fsr2-layout-{}", std::process::id()));
        let dir = kits.join("fsr/sdk2");
        std::fs::create_dir_all(&dir).unwrap();
        for prefix in ["", "lib"] {
            let loader = dir.join(format!("{prefix}amd_fidelityfx_loader_vk.so"));
            let provider = dir.join(format!("{prefix}amd_fidelityfx_upscaler_vk.so"));
            std::fs::write(&loader, b"").unwrap();
            assert!(modular_fsr(&kits).is_none());
            std::fs::write(&provider, b"").unwrap();
            assert_eq!(modular_fsr(&kits), Some(loader.clone()));
            std::fs::remove_file(loader).unwrap();
            assert!(modular_fsr(&kits).is_none());
            std::fs::remove_file(provider).unwrap();
        }
        let _ = std::fs::remove_dir_all(kits);
    }

    #[test]
    fn key_depends_on_every_part() {
        let base = [1u8, 2, 3, 4];
        let k = texture_key(14, 8, 8, &base, None);
        assert_eq!(k, texture_key(14, 8, 8, &base, None));
        assert_ne!(k, texture_key(1, 8, 8, &base, None));
        assert_ne!(k, texture_key(14, 16, 4, &base, None));
        assert_ne!(k, texture_key(14, 8, 8, &[1, 2, 3, 5], None));
        assert_ne!(k, texture_key(14, 8, 8, &base, Some((0, &[]))));
        assert_ne!(texture_key(9, 8, 8, &base, Some((0, &[0, 1]))), texture_key(9, 8, 8, &base, Some((1, &[0, 1]))));
    }

    #[test]
    fn the_painted_key_tells_apart_levels_painted_two_ways() {
        let key = texture_key(1, 8, 4, &[7; 32], None);
        let near = [vec![7u8; 32], vec![1; 8]].concat();
        let far = [vec![7u8; 32], vec![9; 8]].concat();
        assert_ne!(painted_key(key, &near), painted_key(key, &far));
        assert_eq!(painted_key(key, &near), painted_key(key, &near.clone()));
        assert_ne!(painted_key(key, &near), key);
    }

    #[test]
    fn a_pack_says_whether_it_has_copies_for_painted_levels() {
        let pack = std::env::temp_dir().join(format!("sb4-hd-painted-note-{}", std::process::id()));
        std::fs::create_dir_all(&pack).unwrap();
        assert!(!has_painted_copies(&pack), "no note: none");
        std::fs::write(pack.join(BUILD_NOTE), "version = 3\r\nrecipe = 7\r\n").unwrap();
        assert!(!has_painted_copies(&pack));
        std::fs::write(pack.join(BUILD_NOTE), format!("version = 3\nrecipe = 7\n{PAINTED_NOTE}\n")).unwrap();
        assert!(has_painted_copies(&pack));
        let _ = std::fs::remove_dir_all(&pack);
    }

    #[test]
    fn a_manifest_says_which_versions_the_pack_was_made_for() {
        // A pack of today has no such line, and was made for the North American version.
        let old = Manifest::parse("version = 3\nmodel = \"m\"\ntextures = 3057\n").unwrap();
        assert_eq!((old.versions.clone(), old.made_for(), old.is_made_for("SB4E01"), old.is_made_for("SB4P01")), (vec![], vec!["SB4E01".to_string()], true, false));
        assert!(!old.to_text().contains("versions"), "an old manifest is written as it was");
        // Adding a version keeps what was there, in the order it came, once.
        let two = old.clone().with_version("SB4P01").with_version("SB4P01");
        assert_eq!(two.versions, ["SB4E01", "SB4P01"]);
        let text = two.to_text();
        assert!(text.contains("versions = \"SB4E01 SB4P01\""), "{text}");
        assert_eq!(Manifest::parse(&text), Some(two.clone()));
        assert!(two.is_made_for("SB4P01") && !two.is_made_for("SB4J01"));
        // A program that does not know the line reads the rest of the manifest as before.
        assert_eq!(read_manifest_text(&text).map(|m| m.textures), Some(3057));
        // A pack of only another version does not claim the first.
        let only = Manifest { versions: vec!["SB4J01".into()], ..old };
        assert!(!only.is_made_for("SB4E01"));
    }

    /// What a program of recipe 8 and older (no `versions` key) makes of a manifest: it reads the keys it knows.
    fn read_manifest_text(text: &str) -> Option<Manifest> {
        let mut lines = text.lines().filter(|line| !line.starts_with("versions"));
        let kept: String = lines.by_ref().map(|line| format!("{line}\n")).collect();
        Manifest::parse(&kept)
    }

    #[test]
    fn manifest_round_trip() {
        let m = Manifest { version: PACK_VERSION, model: "pbrify-v4".into(), textures: 3400, versions: Vec::new() };
        assert_eq!(Manifest::parse(&m.to_text()), Some(m));
        assert_eq!(Manifest::parse("version = 1\n"), None);
    }

    #[test]
    fn key_is_stable() {
        // The pack on disk is found by these values; changing the hash orphans every pack.
        assert_eq!(file_name(texture_key(0, 1, 1, &[0; 32], None)).len(), 20);
        assert_eq!(texture_key(0, 1, 1, &[0; 32], None), 0x9038_f1ed_c393_307a);
    }
}
