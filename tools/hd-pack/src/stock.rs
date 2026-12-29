//! `stock`: every texture the game has and what the pack holds for it, one line each, so the
//! whole of it can be counted: copies, textures left as they are and why, and the textures the
//! game never asks the pack for.

use crate::scan::Found;
use crate::upscale::{self, Rgba};
use std::path::Path;

/// Where a texture is held, by the first place the scan found it and every other.
pub fn class_of(f: &Found) -> &'static str {
    let held_in = |text: &str| f.texture.source.contains(text) || f.uses.iter().any(|u| u.contains(text));
    if held_in(".brfnt") {
        "font"
    } else if held_in("LayoutData/") || f.texture.source.ends_with(".tpl") {
        "layout"
    } else if held_in("ParticleData/") {
        "particle"
    } else if f.texture.source.contains(".bdl") || f.texture.source.contains(".bmd") {
        "model"
    } else {
        "other"
    }
}

/// Every level of the texture decoded back to back, as the game's texture cache holds it.
pub fn all_levels(f: &Found) -> Vec<u8> {
    let mut rgba = Vec::new();
    for level in 0..f.texture.levels.max(1) {
        rgba.extend_from_slice(&upscale::decode_level(&f.texture, level).pixels);
    }
    rgba
}

/// What the pack in `pack` holds for the texture: `copy`, `left` (an `.original` marker: left
/// as it is) or `none`.
pub fn held(pack: &Path, f: &Found) -> &'static str {
    if crate::pack::file_for(pack, f.key).is_file() {
        "copy"
    } else if crate::pack::left_out_marker(pack, f.key).is_file() {
        "left"
    } else {
        "none"
    }
}

/// How many distinct colours (with alpha) the picture has, up to `limit`.
pub fn colours(img: &Rgba, limit: usize) -> usize {
    let mut seen = std::collections::HashSet::new();
    for p in img.pixels.chunks_exact(4) {
        seen.insert([p[0], p[1], p[2], p[3]]);
        if seen.len() >= limit {
            break;
        }
    }
    seen.len()
}

/// One line per texture, tab-separated, with a heading line.
pub fn table(found: &[Found], pack: &Path) -> String {
    let mut out = String::from("key\tclass\tformat\twidth\theight\tlevels\twrap\tuses\theld\tmade\tsmall\tcolours\tpainted\tpaletted\treview\tplace\n");
    // How the build made each copy, when the pack says (the last word on a key counts).
    let made: std::collections::HashMap<String, String> = std::fs::read_to_string(pack.join(crate::pack::MADE))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(' ').map(|(k, m)| (k.to_string(), m.to_string())))
        .collect();
    for f in found {
        let t = &f.texture;
        let level0 = upscale::decode_level(t, 0);
        let painted = sb4_gx::texture::PaintedMips::of(&all_levels(f), t.width, t.height, t.levels.max(1));
        let review = match crate::reviewed::action(f.key) {
            Some(crate::reviewed::Action::Leave) => "leave",
            Some(crate::reviewed::Action::Gentle) => "gentle",
            Some(crate::reviewed::Action::Smooth) => "smooth",
            None => "-",
        };
        out += &format!(
            "{:016x}\t{}\t{}\t{}\t{}\t{}\t{:?}/{:?}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}|{}\n",
            f.key,
            class_of(f),
            t.format,
            t.width,
            t.height,
            t.levels,
            t.wrap_s,
            t.wrap_t,
            f.uses.len(),
            held(pack, f),
            made.get(&format!("{:016x}", f.key)).map_or("-", String::as_str),
            u8::from(t.width <= 8 && t.height <= 8),
            colours(&level0, 65),
            match (painted.color, painted.alpha) {
                (true, true) => "both",
                (true, false) => "colour",
                (false, true) => "alpha",
                (false, false) => "-",
            },
            u8::from(t.palette.is_some()),
            review,
            t.source,
            t.name
        );
    }
    out
}
