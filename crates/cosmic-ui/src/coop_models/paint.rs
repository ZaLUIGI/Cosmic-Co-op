//! Yoshi's textures: how a pixel of them is painted in a player's colour, and other names for a copy's, so that it
//! does not share the game's own Yoshi's.

use std::collections::HashSet;

use sb4_assets::{be, encode::rarc_hash};
use sb4_settings::YoshiColour;

use crate::power_looks::star_hue;

pub const YOSHI_TEXTURES: [&str; 6] = ["YoshiGreen", "YoshiHand", "YoshiEtc", "YoshiShoes", "YoshiWhite", "YoshiEgg"];
const MODEL_MAGIC: &[u8] = b"J3D2bdl4";
const MODEL_HEADER: usize = 0x20;
/// The brightness of the game's green, which a repainted pixel is shaded against.
const GREEN_BRIGHTNESS: f32 = 171.0 / 255.0;

fn u16_at(d: &[u8], at: usize) -> usize {
    be::u16(d, at).unwrap_or(0).into()
}

fn u32_at(d: &[u8], at: usize) -> usize {
    be::u32(d, at).unwrap_or(0) as usize
}

fn put_u16(d: &mut [u8], at: usize, value: u16) {
    d[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

/// The start and size of each of a model's sections, or None if the section list is cut off.
pub fn sections(model: &[u8]) -> Option<Vec<(usize, usize)>> {
    if model.len() < MODEL_HEADER || !model.starts_with(MODEL_MAGIC) {
        return None;
    }
    let mut found = Vec::new();
    let mut at = MODEL_HEADER;
    for _ in 0..u32_at(model, 0x0C) {
        let size = be::u32(model, at + 4)? as usize;
        if size < 8 || at + size > model.len() {
            return None;
        }
        found.push((at, size));
        at += size;
    }
    Some(found)
}

/// The start of a model's section called `tag`.
pub fn section(model: &[u8], tag: &[u8; 4]) -> Option<usize> {
    sections(model)?.into_iter().map(|(at, _)| at).find(|&at| model[at..].starts_with(tag))
}

/// One pixel with the share of Yoshi's green in it taken toward `colour`.
pub fn yoshi_paint(px: [u8; 4], colour: YoshiColour) -> [u8; 4] {
    green_to(px, colour.rgb())
}

pub(super) fn green_to(px: [u8; 4], target: [u8; 3]) -> [u8; 4] {
    let [r, g, b] = [px[0], px[1], px[2]].map(|c| f32::from(c) / 255.0);
    let top = r.max(g).max(b);
    let spread = top - r.min(g).min(b);
    if top <= 0.02 || spread <= 0.0 || g < top {
        return px;
    }
    let saturation = spread / top;
    let hue = 60.0 * (2.0 + (b - r) / spread);
    let hue_share = match hue {
        h if h < 70.0 => 0.0,
        h if h < 85.0 => (h - 70.0) / 15.0,
        h if h <= 150.0 => 1.0,
        h if h < 170.0 => (170.0 - h) / 20.0,
        _ => 0.0,
    };
    let share = hue_share * ((saturation - 0.15) / 0.2).clamp(0.0, 1.0);
    if share <= 0.0 {
        return px;
    }
    let shade = top / GREEN_BRIGHTNESS;
    let mix = |from: f32, to: u8| {
        let to = (f32::from(to) / 255.0 * shade).clamp(0.0, 1.0);
        ((from + (to - from) * share) * 255.0).round() as u8
    };
    [mix(r, target[0]), mix(g, target[1]), mix(b, target[2]), px[3]]
}

/// One pixel in the colours of the rainbow, `phase` from 0 to 1 along them; the dark outlines stay.
pub fn rainbow_paint(px: [u8; 4], phase: f32) -> [u8; 4] {
    let [r, g, b] = [px[0], px[1], px[2]].map(|c| f32::from(c) / 255.0);
    let top = r.max(g).max(b);
    if top < 0.2 {
        return px;
    }
    let saturation = 0.35 + 0.5 * (top - r.min(g).min(b)) / top;
    let value = 0.55 + 0.45 * top;
    let [r, g, b] = star_hue(phase).map(|part| (value * (1.0 - saturation * (1.0 - part)) * 255.0).round() as u8);
    [r, g, b, px[3]]
}

fn is_yoshi_texture(name: &[u8], renamed: bool) -> bool {
    YOSHI_TEXTURES.iter().any(|y| name == y.as_bytes() || (renamed && name.len() > 1 && name[1..] == y.as_bytes()[1..]))
}

/// Gives Yoshi's textures in a model names of their own. False if it is not the J3D file expected.
pub fn rename_textures(model: &mut [u8]) -> bool {
    let Some(tex) = section(model, b"TEX1") else { return false };
    let names = tex + u32_at(model, tex + 0x10);
    let named = u16_at(model, names);
    let mut renamed = HashSet::new();
    for i in 0..named {
        let at = names + u16_at(model, names + 4 + i * 4 + 2);
        if at >= model.len() {
            return false;
        }
        let name = be::cstr(model, at, model.len()).unwrap_or_default();
        if !is_yoshi_texture(name.as_bytes(), renamed.contains(&at)) {
            continue;
        }
        if renamed.insert(at) {
            model[at] = model[at].to_ascii_lowercase();
        }
    }
    for i in 0..named {
        let entry = names + 4 + i * 4;
        let at = names + u16_at(model, entry + 2);
        if let Some(name) = model.get(at..).and(be::cstr(model, at, model.len())) {
            put_u16(model, entry, rarc_hash(&name));
        }
    }
    !renamed.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model whose one texture is called `name`.
    fn model(name: &str) -> Vec<u8> {
        let mut m = vec![0u8; 0x60];
        m[..8].copy_from_slice(MODEL_MAGIC);
        m[0x0C..0x10].copy_from_slice(&1u32.to_be_bytes());
        let tex = MODEL_HEADER;
        m[tex..tex + 4].copy_from_slice(b"TEX1");
        m[tex + 4..tex + 8].copy_from_slice(&0x40u32.to_be_bytes());
        m[tex + 0x10..tex + 0x14].copy_from_slice(&0x20u32.to_be_bytes());
        let names = tex + 0x20;
        m[names..names + 2].copy_from_slice(&1u16.to_be_bytes());
        m[names + 4..names + 6].copy_from_slice(&rarc_hash(name).to_be_bytes());
        m[names + 6..names + 8].copy_from_slice(&8u16.to_be_bytes());
        m[names + 8..names + 8 + name.len()].copy_from_slice(name.as_bytes());
        m
    }

    #[test]
    fn a_name_hash_follows_its_name() {
        assert_eq!(rarc_hash("a"), 97);
        assert_eq!(rarc_hash("ab"), 97 * 3 + 98);
    }

    #[test]
    fn green_moves_toward_the_colour_and_other_colours_stay() {
        let green = [51, 171, 45, 255];
        assert_eq!(yoshi_paint(green, YoshiColour::Green), green);
        let red = yoshi_paint(green, YoshiColour::Red);
        assert!(red[0] > red[1] && red[0] > red[2], "{red:?}");
        let saddle = [200, 30, 30, 255];
        assert_eq!(yoshi_paint(saddle, YoshiColour::Blue), saddle);
    }

    #[test]
    fn a_rainbow_keeps_the_outlines() {
        let outline = [30, 40, 20, 255];
        assert_eq!(rainbow_paint(outline, 0.3), outline);
        let [r, g, b, _] = rainbow_paint([51, 171, 45, 255], 0.0);
        assert!(r > g && g == b);
    }

    #[test]
    fn a_texture_is_renamed() {
        let mut m = model("YoshiGreen");
        assert!(rename_textures(&mut m));
        let names = MODEL_HEADER + 0x20;
        assert_eq!(&m[names + 8..names + 18], b"yoshiGreen");
        assert_eq!(be::u16(&m, names + 4), Some(rarc_hash("yoshiGreen")));
    }

    #[test]
    fn a_model_without_a_yoshi_texture_is_refused() {
        assert!(!rename_textures(&mut model("Other")));
        assert!(!rename_textures(&mut [0u8; 8]));
    }
}
