//! What a power-up does to the colours of a character with a model of their own. Mario's suits are
//! models of his; here the character's own textures are painted: part by part where the outfit's
//! parts are known, else by brightness from a dark colour to a light one.

mod outfits;

use std::path::Path;

use sb4_assets::archive::Archive;
use sb4_assets::be;
use sb4_formats::gxtex;
use sb4_settings::Character;

use crate::cmpr::{cmpr_repaint, cmpr_repaint_ends};
use crate::coop_models::section;

/// `MarioActor`'s player modes.
pub const STAR: u16 = 1;
pub const FIRE: u16 = 2;
pub const ICE: u16 = 3;
pub const BEE: u16 = 4;
pub const FLYING: u16 = 7;
pub const CLOUD: u16 = 12;
pub const ROCK: u16 = 13;

/// The steps the Rainbow Star's colours are painted in.
pub const STAR_STEPS: u32 = 12;

type Px = [u8; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Own,
    /// In the colours of a player mode.
    Form(u16),
    /// At one of the [`STAR_STEPS`] of the Rainbow Star.
    Star(u32),
}

/// A power-up's colours by brightness.
struct Tint {
    dark: [u8; 3],
    light: [u8; 3],
    amount: f32,
    /// Skin takes them too.
    skin: bool,
}

const fn tint(dark: [u8; 3], light: [u8; 3], amount: f32, skin: bool) -> Tint {
    Tint { dark, light, amount, skin }
}

const FUR: &str = "ScoreAttackManFur";
const BLACK_FUR: Tint = tint([14, 13, 16], [64, 62, 68], 1.0, true);
const TOADS_BODY: &str = "PinokioBody";

fn tint_of(mode: u16) -> Option<Tint> {
    Some(match mode {
        FIRE => tint([200, 30, 28], [252, 250, 248], 0.75, false),
        ICE => tint([50, 120, 225], [225, 245, 255], 0.75, true),
        BEE => tint([55, 32, 12], [255, 205, 25], 0.7, false),
        CLOUD => tint([105, 165, 235], [255, 255, 255], 0.75, false),
        ROCK => tint([78, 70, 62], [196, 186, 172], 0.94, true),
        FLYING => tint([16, 16, 20], [84, 84, 92], 0.85, false),
        _ => return None,
    })
}

/// The colour of the one register that Toad's spots and vest share, under a power-up.
pub fn toads_register(mode: u16) -> Option<[i16; 3]> {
    let colour = match mode {
        // His texture has the colours then.
        FIRE => return Some([0; 3]),
        BEE => [30, 24, 20],
        CLOUD => [150, 176, 212],
        ICE | ROCK => tint_of(mode)?.dark,
        _ => tint_of(mode)?.light,
    };
    // The game's material doubles it over a grey.
    Some(colour.map(|c| (f32::from(c) / 255.0 * 314.0 - 103.0).round() as i16))
}

/// The hue the Rainbow Star is at, `phase` from 0 to 1, each colour from 0 to 1.
pub fn star_hue(phase: f32) -> [f32; 3] {
    let hue = phase.rem_euclid(1.0) * 6.0;
    let f = hue.fract();
    match hue as u32 {
        0 => [1.0, f, 0.0],
        1 => [1.0 - f, 1.0, 0.0],
        2 => [0.0, 1.0, f],
        3 => [0.0, 1.0 - f, 1.0],
        4 => [f, 0.0, 1.0],
        _ => [1.0, 0.0, 1.0 - f],
    }
}

/// How a character looks in a player mode. `fire_outfit`: they are in one made for it; `star_colours`: their model
/// has the star's colours as an animation; `step` counts the star's steps.
pub fn look_in(mode: u16, fire_outfit: bool, star_colours: bool, step: u32) -> Look {
    match mode {
        STAR if !star_colours => Look::Star(step % STAR_STEPS),
        FIRE if fire_outfit => Look::Own,
        _ if tint_of(mode).is_some() => Look::Form(mode),
        _ => Look::Own,
    }
}

/// Paints one of a character's textures, from the colours the model came with. `stone` is Rock Mario's.
pub fn paint(character: Character, look: Look, name: &str, (width, height): (usize, usize), data: &mut [u8], stone: &Stone) {
    let mode = match look {
        Look::Own => return,
        Look::Star(step) => {
            let hue = star_hue(step as f32 / STAR_STEPS as f32);
            return cmpr_repaint(data, width, height, |_, _, px| star_pixel(px, hue));
        }
        Look::Form(mode) => mode,
    };
    match (character, mode) {
        (Character::Toad, FIRE) if name == TOADS_BODY => cmpr_repaint(data, width, height, |_, y, px| fire_toad(px, (y as f32 + 0.5) / height as f32)),
        (Character::Chimp, FLYING) if name == FUR => cmpr_repaint(data, width, height, |_, _, px| tint_pixel(px, &BLACK_FUR)),
        (Character::Toad, FIRE) | (Character::Chimp, FLYING) => {}
        _ if keeps_its_colour(name, mode) => {}
        _ => match outfits::swaps(character, mode) {
            Some(swaps) => {
                let size = (width as f32, height as f32);
                let swap = |x, y, px| outfits::swap_pixel(px, (x, y), size, swaps, stone);
                // Stone has a grain of its own; plain colours keep the game's shading.
                if outfits::has_stone(swaps) { cmpr_repaint(data, width, height, swap) } else { cmpr_repaint_ends(data, width, height, swap) }
            }
            None => {
                let Some(tint) = tint_of(mode) else { return };
                cmpr_repaint(data, width, height, |_, _, px| tint_pixel(px, &tint));
            }
        },
    }
}

/// Skin, eyes, hair and metal stay as they are; as ice all but the eyes and the mouth is ice.
fn keeps_its_colour(name: &str, mode: u16) -> bool {
    const FACE: [&str; 4] = ["eye", "mouth", "teeth", "tongue"];
    const REST: [&str; 6] = ["skin", "face", "hair", "metal", "glass", "crown"];
    let name = name.to_ascii_lowercase();
    let has = |part: &&str| name.contains(*part);
    FACE.iter().any(|part| has(part)) || (mode != ICE && REST.iter().any(|part| has(part)))
}

/// A pixel's hue in degrees, its saturation and its brightness.
pub(crate) fn hsv(px: Px) -> (f32, f32, f32) {
    let [r, g, b] = [px[0], px[1], px[2]].map(|c| f32::from(c) / 255.0);
    let top = r.max(g).max(b);
    let spread = top - r.min(g).min(b);
    if spread <= 0.0 {
        return (0.0, 0.0, top);
    }
    let hue = match top {
        _ if top == r => (60.0 * ((g - b) / spread)).rem_euclid(360.0),
        _ if top == g => 60.0 * ((b - r) / spread + 2.0),
        _ => 60.0 * ((r - g) / spread + 4.0),
    };
    (hue, spread / top, top)
}

fn byte(value: f32) -> u8 {
    value.clamp(0.0, 255.0).round() as u8
}

fn tint_pixel(px: Px, tint: &Tint) -> Px {
    let (hue, saturation, brightness) = hsv(px);
    if !tint.skin && brightness > 0.45 && (8.0..=45.0).contains(&hue) && (0.15..=0.65).contains(&saturation) {
        return px;
    }
    let [r, g, b] = [px[0], px[1], px[2]].map(f32::from);
    let luma = ((0.299 * r + 0.587 * g + 0.114 * b) / 255.0).clamp(0.0, 1.0);
    let part = |i: usize| {
        let (dark, light, from) = (f32::from(tint.dark[i]), f32::from(tint.light[i]), f32::from(px[i]));
        byte(from + (dark + (light - dark) * luma - from) * tint.amount)
    };
    [part(0), part(1), part(2), px[3]]
}

fn star_pixel(px: Px, hue: [f32; 3]) -> Px {
    let part = |i: usize| (f32::from(px[i]) * 0.55 + hue[i] * 150.0 + 40.0).clamp(0.0, 255.0) as u8;
    [part(0), part(1), part(2), px[3]]
}

/// Toad with a Fire Flower: a yellow cap with red spots, a red vest and red trousers. The cap is at the top of his
/// texture, his vest under it, and his trousers last; his material shows twice the square of what is painted.
fn fire_toad(px: Px, down: f32) -> Px {
    const RED: [u8; 3] = [214, 32, 26];
    const YELLOW: [u8; 3] = [250, 200, 24];
    let [r, g, b] = [px[0], px[1], px[2]].map(|c| f32::from(c) / 255.0);
    let top = r.max(g).max(b);
    if top - r.min(g).min(b) > 0.12 {
        return px;
    }
    let white = top > 0.8;
    let colour = match down {
        d if d < 0.39 => if white { YELLOW } else { RED },
        d if d < 0.69 && top < 0.75 => RED,
        d if d >= 0.58 && white => RED,
        _ => return px,
    };
    let shade = 0.75 + 0.25 * top / if white { 0.97 } else { 0.58 };
    let [r, g, b] = colour.map(|c| byte((f32::from(c) / 255.0 / 2.0).sqrt() * 255.0 * shade));
    [r, g, b, px[3]]
}

/// The stone Rock Mario is made of: a square of it from his own texture.
#[derive(Default)]
pub struct Stone(Vec<Px>);

const STONE_SIDE: usize = 128;
const STONE_TEXTURE: &str = "RockMarioBody";

impl Stone {
    /// `files` is the game's `files` folder. Without his model the stone is a plain grey.
    pub fn read(files: &Path) -> Stone {
        let read = || {
            let archive = Archive::open(std::fs::read(sb4_disc::replaced(files.join("ObjectData/RockMario.arc"))).ok()?)?;
            Stone::from_model(archive.bytes(archive.find_suffix("RockMario.bdl")?))
        };
        read().unwrap_or_default()
    }

    fn from_model(model: &[u8]) -> Option<Stone> {
        let textures = section(model, b"TEX1")?;
        let word = |at: usize| be::u32(model, at).map(|v| v as usize);
        let half = |at: usize| be::u16(model, at).map(usize::from);
        let (headers, names) = (textures + word(textures + 0x0C)?, textures + word(textures + 0x10)?);
        for i in 0..half(textures + 8)? {
            let name = be::cstr(model, names + half(names + 4 + 4 * i + 2)?, model.len())?;
            let header = headers + 0x20 * i;
            if !name.starts_with(STONE_TEXTURE) || u32::from(*model.get(header)?) != gxtex::CMPR {
                continue;
            }
            let (width, height) = (half(header + 2)?, half(header + 4)?);
            let pixels = gxtex::decode(gxtex::CMPR, width as u32, height as u32, model.get(header + word(header + 0x1C)?..)?, None)?;
            if width < STONE_SIDE || height < STONE_SIDE {
                return None;
            }
            // The left half of the texture is plain stone.
            let at = |x: usize, y: usize| pixels[(y * width + x) * 4..][..4].try_into().unwrap();
            return Some(Stone((0..STONE_SIDE * STONE_SIDE).map(|i| at(i % STONE_SIDE, i / STONE_SIDE)).collect()));
        }
        None
    }

    /// Covers the M on Rock Mario's helmet and the white it is on.
    pub fn cover_emblem(&self, (width, height): (usize, usize), data: &mut [u8]) {
        cmpr_repaint(data, width, height, |x, y, px| {
            let (_, saturation, brightness) = hsv(px);
            if brightness > 0.72 || (brightness > 0.2 && saturation > 0.45) { self.pixel((x, y), 0.9, px[3]) } else { px }
        });
    }

    /// The stone at a texture's pixel, as bright as `shade` says (1: as it is).
    fn pixel(&self, (x, y): (u32, u32), shade: f32, alpha: u8) -> Px {
        let i = y as usize % STONE_SIDE * STONE_SIDE + x as usize % STONE_SIDE;
        let [r, g, b, _] = self.0.get(i).copied().unwrap_or([138, 128, 114, 255]);
        let light = 0.25 + 0.85 * shade.min(1.15);
        [byte(f32::from(r) * light), byte(f32::from(g) * light), byte(f32::from(b) * light), alpha]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YELLOW: Px = [242, 200, 20, 255];

    #[test]
    fn a_fire_outfit_and_a_star_animation_need_no_paint() {
        assert_eq!(look_in(FIRE, true, true, 0), Look::Own);
        assert_eq!(look_in(FIRE, false, true, 0), Look::Form(FIRE));
        assert_eq!(look_in(STAR, false, true, 5), Look::Own);
        assert_eq!(look_in(STAR, false, false, 15), Look::Star(3));
        assert_eq!(look_in(0, false, true, 0), Look::Own);
    }

    #[test]
    fn skin_keeps_its_colour_but_as_stone_and_ice() {
        let skin = [250, 200, 160, 255];
        assert_eq!(tint_pixel(skin, &tint_of(FIRE).unwrap()), skin);
        assert_ne!(tint_pixel(skin, &tint_of(ROCK).unwrap()), skin);
        assert!(keeps_its_colour("Peach_Hair", CLOUD) && !keeps_its_colour("Peach_Hair", ICE));
        assert!(keeps_its_colour("DaisyEye", ICE));
    }

    #[test]
    fn a_shirt_turns_white_with_a_fire_flower() {
        let swaps = outfits::swaps(Character::Wario, FIRE).unwrap();
        let [r, g, b, _] = outfits::swap_pixel(YELLOW, (0, 0), (64.0, 64.0), swaps, &Stone::default());
        assert!(r > 230 && g > 230 && b > 225, "{r} {g} {b}");
        let shoe = [40, 150, 60, 255];
        assert_eq!(outfits::swap_pixel(shoe, (0, 0), (64.0, 64.0), swaps, &Stone::default()), shoe);
    }

    #[test]
    fn toads_register_is_free_where_his_texture_has_the_colours() {
        assert_eq!(toads_register(FIRE), Some([0; 3]));
        assert_eq!(toads_register(0), None);
        assert_eq!(toads_register(FLYING), Some([0, 0, 10]));
    }

    #[test]
    fn hues_go_round() {
        assert_eq!(hsv([255, 0, 0, 255]), (0.0, 1.0, 1.0));
        assert_eq!(hsv([0, 0, 255, 255]).0, 240.0);
        assert_eq!(hsv([255, 0, 128, 255]).0.round(), 330.0);
    }
}
