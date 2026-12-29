//! What each texture's surface is made of beside its colour, for the path tracer: the list the
//! pack builder writes (`sb4-hd-pack maps`) and the files beside it in the pack folder.
//!
//! The list (`materials.txt`) has a line for every texture of the game: whether it has a normal
//! map (`<key>.n.dds`) and a material map (`<key>.m.dds`), how rough and how much of a metal it is
//! on the whole, and what kind of picture it is where it is no surface's colour (a reflection's, a
//! highlight's, numbers). The game reads the list once as it starts; the maps are read as the
//! surfaces that use them come into a traced scene. They go by the same key as the pack's colour
//! copies ([`crate::texture_key`]) and do not depend on those being shown.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The list's file, in the pack folder: a heading line (`materials <layout> recipe <n>`), then a
/// line a texture, `<key> <flags> <roughness> <metallic> <colour copy's mark>`: the key as 16 hex
/// digits, the flags in hex (see [`flag`]), roughness and metallic 0 to 255, and the builder's
/// mark of the colour copy the maps were made from (0 where there is none).
pub const INDEX: &str = "materials.txt";

/// The list's and the maps' layout: another number is another format, which this code does not
/// read.
pub const LAYOUT: u32 = 1;

/// What the list says of a texture, a bit each.
pub mod flag {
    /// It has a normal map ([`super::normal_file`]).
    pub const NORMAL: u32 = 1;
    /// It has a material map ([`super::material_file`]).
    pub const MATERIAL: u32 = 2;
    /// It is the picture of a reflection: what a surface drawn with it reflects. Such a surface
    /// is glossy.
    pub const REFLECTION: u32 = 4;
    /// And that reflection is a metal's.
    pub const METAL_REFLECTION: u32 = 8;
    /// It is the picture of a highlight: a surface drawn with it shines.
    pub const HIGHLIGHT: u32 = 16;
    /// Some of its texels give light of their own (the material map's alpha says which).
    pub const GLOWS: u32 = 32;
    /// It is read as numbers, or is no surface's colour: a mask, a noise, what bends another
    /// texture, a shadow. It says nothing of a material.
    pub const NUMBERS: u32 = 64;
}

/// A texture's normal map: BC5, x in red and y in green, each 0-255 for -1 to 1; x grows with u
/// (to the right in the picture), y with v (downwards), and z, rebuilt from them, points out of
/// the surface.
pub fn normal_file(pack: &Path, key: u64) -> PathBuf {
    pack.join(format!("{key:016x}.n.dds"))
}

/// A texture's material map: BC7; red is roughness, green metallic, blue how much of the light
/// from around its hollows keep, and alpha is whole where a texel gives no light of its own, 0
/// where all of its colour is light.
pub fn material_file(pack: &Path, key: u64) -> PathBuf {
    pack.join(format!("{key:016x}.m.dds"))
}

/// What the list says of one texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Material {
    pub flags: u32,
    /// 0 (a mirror) to 255 (chalk), and 0 (no metal) to 255 (a metal): of the whole of it, where
    /// it has no map of them.
    pub roughness: u8,
    pub metallic: u8,
}

/// A line of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: u64,
    pub material: Material,
    /// The builder's mark of the colour copy the maps were made from; 0 where there is none.
    pub copy: u64,
}

fn heading(recipe: u32) -> String {
    format!("materials {LAYOUT} recipe {recipe}")
}

/// The list in `pack`, with the recipe it was made by; `None` where there is none, or one of
/// another layout.
pub fn read(pack: &Path) -> Option<(u32, Vec<Entry>)> {
    parse(&std::fs::read_to_string(pack.join(INDEX)).ok()?)
}

fn parse(text: &str) -> Option<(u32, Vec<Entry>)> {
    let mut lines = text.lines();
    let mut first = lines.next()?.split_whitespace();
    if (first.next(), first.next().and_then(|n| n.parse().ok()), first.next()) != (Some("materials"), Some(LAYOUT), Some("recipe")) {
        return None;
    }
    let recipe = first.next()?.parse().ok()?;
    let entries = lines
        .filter_map(|line| {
            let mut w = line.split_whitespace();
            Some(Entry {
                key: w.next().filter(|key| key.len() == 16).and_then(|key| u64::from_str_radix(key, 16).ok())?,
                material: Material { flags: u32::from_str_radix(w.next()?, 16).ok()?, roughness: w.next()?.parse().ok()?, metallic: w.next()?.parse().ok()? },
                copy: u64::from_str_radix(w.next()?, 16).ok()?,
            })
        })
        .collect();
    Some((recipe, entries))
}

/// Writes the list to `pack`, whole or not at all.
pub fn write(pack: &Path, recipe: u32, entries: &[Entry]) -> std::io::Result<()> {
    let mut text = heading(recipe) + "\n";
    for e in entries {
        text += &format!("{:016x} {:x} {} {} {:016x}\n", e.key, e.material.flags, e.material.roughness, e.material.metallic, e.copy);
    }
    let tmp = pack.join(format!("{INDEX}.tmp"));
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, pack.join(INDEX))).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Every texture's material by its key, as the game holds the list.
pub type Materials = HashMap<u64, Material>;

/// The list in `pack` for the game: `None` where the pack has none (its maps were never made).
pub fn load(pack: &Path) -> Option<Materials> {
    let (_, entries) = read(pack)?;
    Some(entries.into_iter().map(|e| (e.key, e.material)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read_back_as_it_was_written() {
        let dir = std::env::temp_dir().join(format!("sb4-materials-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let entries = vec![
            Entry { key: 0xAB, material: Material { flags: flag::NORMAL | flag::MATERIAL, roughness: 200, metallic: 0 }, copy: 0x1234 },
            Entry { key: 0xFFFF_0000_0000_00CD, material: Material { flags: flag::REFLECTION | flag::METAL_REFLECTION, roughness: 178, metallic: 255 }, copy: 0 },
        ];
        write(&dir, 7, &entries).unwrap();
        assert_eq!(read(&dir), Some((7, entries.clone())));
        let materials = load(&dir).unwrap();
        assert_eq!((materials.len(), materials[&0xAB]), (2, entries[0].material));
        assert!(!dir.join(format!("{INDEX}.tmp")).exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read(&dir), None);
    }

    #[test]
    fn a_list_of_another_layout_or_a_damaged_line_is_not_read() {
        assert_eq!(parse("materials 2 recipe 1\n00000000000000ab 3 200 0 0000000000001234\n"), None);
        assert_eq!(parse("something else\n"), None);
        assert_eq!(parse(""), None);
        let (recipe, entries) = parse("materials 1 recipe 3\n00000000000000ab 3 200 0 0000000000001234\nab 3 200 0 0\n00000000000000cd 3 999 0 0\n00000000000000ef 40 128 255 0000000000000000\n").unwrap();
        assert_eq!(recipe, 3);
        assert_eq!(entries.iter().map(|e| e.key).collect::<Vec<_>>(), [0xab, 0xef], "a short key and a roughness past 255 are no entries");
    }

    #[test]
    fn the_maps_go_by_the_colour_copys_key_and_are_not_taken_for_it() {
        let pack = Path::new("pack");
        assert_eq!(normal_file(pack, 0xAB), pack.join("00000000000000ab.n.dds"));
        assert_eq!(material_file(pack, 0xAB), pack.join("00000000000000ab.m.dds"));
        // (The game and the launcher take a file for a colour copy by its name: 16 hex digits
        // and `.dds`, no more.)
        for name in ["00000000000000ab.n.dds", "00000000000000ab.m.dds"] {
            let stem = name.strip_suffix(".dds").unwrap();
            assert_ne!(stem.len(), 16);
            assert_ne!(name, crate::file_name(0xAB));
        }
    }
}
