//! The parts of each character's outfit, found in their textures by hue, saturation and brightness (and
//! by place, where two parts share a colour), and the colour each takes under a power-up.

use std::collections::HashMap;
use std::sync::OnceLock;

use sb4_settings::Character;

use super::{BEE, CLOUD, FIRE, FLYING, Px, ROCK, Stone, byte, hsv};

/// A part of an outfit. `reference` is how bright it usually is: a pixel that bright takes the new colour as it is.
#[derive(Clone, Copy)]
struct Part {
    /// In degrees.
    hue: [f32; 2],
    saturation: [f32; 2],
    brightness: [f32; 2],
    reference: f32,
    /// Its place in the texture: left, top, right and bottom, from 0 to 1.
    place: [f32; 4],
}

const fn part(hue: [f32; 2], saturation: [f32; 2], brightness: [f32; 2], reference: f32) -> Part {
    Part { hue, saturation, brightness, reference, place: [0.0, 0.0, 1.0, 1.0] }
}

const fn part_at(place: [f32; 4], part: Part) -> Part {
    Part { place, ..part }
}

const WARIO_YELLOW: Part = part([38.0, 75.0], [0.40, 1.0], [0.30, 1.0], 0.95);
const WARIO_PURPLE: Part = part([255.0, 330.0], [0.25, 1.0], [0.0, 1.0], 0.55);
const WARIO_GREEN: Part = part([80.0, 170.0], [0.30, 1.0], [0.0, 1.0], 0.60);
const WALUIGI_PURPLE: Part = part([244.0, 320.0], [0.30, 1.0], [0.30, 1.0], 0.62);
const WALUIGI_NAVY: Part = part([200.0, 244.0], [0.20, 1.0], [0.0, 1.0], 0.38);
const WALUIGI_ORANGE: Part = part([12.0, 48.0], [0.60, 1.0], [0.30, 1.0], 0.90);
/// Daisy's crown is above her dress in its texture; its trims have the colour of her hair.
const DAISY_YELLOW: Part = part_at([0.0, 0.2, 1.0, 1.0], part([30.0, 62.0], [0.45, 1.0], [0.40, 1.0], 0.90));
const DAISY_HEM: Part = part_at([0.0, 0.78, 1.0, 1.0], part([0.0, 30.0], [0.50, 1.0], [0.30, 1.0], 0.80));
const DAISY_PUFFS: Part = part_at([0.45, 0.45, 0.82, 0.78], part([0.0, 30.0], [0.50, 1.0], [0.30, 1.0], 0.80));
/// Peach's lips are redder than any of her dress.
const PEACH_PINK: Part = part([295.0, 355.0], [0.25, 0.56], [0.45, 1.0], 1.0);
const PEACH_DEEP: Part = part([295.0, 355.0], [0.56, 0.90], [0.30, 1.0], 0.84);
const PEACH_SKIRT: Part = part([295.0, 355.0], [0.25, 0.90], [0.30, 1.0], 1.0);
const PEACH_STRIPES: [Part; 2] = [part_at([0.0, 0.60, 1.0, 0.68], PEACH_SKIRT), part_at([0.0, 0.80, 1.0, 0.88], PEACH_SKIRT)];
const ROSALINA_TEAL: Part = part([150.0, 205.0], [0.15, 1.0], [0.0, 0.66], 0.58);
const ROSALINA_CYAN: Part = part([150.0, 205.0], [0.08, 1.0], [0.66, 1.0], 0.92);
const ROSALINA_DEEP: Part = part([150.0, 205.0], [0.45, 1.0], [0.0, 0.72], 0.65);
const CHIMP_BLUE: Part = part([185.0, 225.0], [0.45, 1.0], [0.0, 1.0], 0.90);
const CHIMP_PURPLE: Part = part([250.0, 300.0], [0.35, 1.0], [0.0, 1.0], 0.70);
const CHIMP_YELLOW: Part = part([45.0, 65.0], [0.60, 1.0], [0.50, 1.0], 1.0);
const LUIGI_GREEN: Part = part([85.0, 160.0], [0.45, 1.0], [0.20, 1.0], 0.62);
const TOAD_WHITE: Part = part([0.0, 360.0], [0.0, 0.18], [0.60, 1.0], 0.96);

#[derive(Clone, Copy, PartialEq)]
enum Paint {
    Colour([u8; 3]),
    Stone,
}

const fn colour(r: u8, g: u8, b: u8) -> Paint {
    Paint::Colour([r, g, b])
}

const WHITE: Paint = colour(250, 250, 246);
const BEE_YELLOW: Paint = colour(255, 196, 16);
const BEE_BLACK: Paint = colour(38, 28, 22);
const BEE_BROWN: Paint = colour(70, 40, 20);
const CLOUD_BLUE: Paint = colour(160, 184, 216);
const CLOUD_GREY: Paint = colour(205, 212, 224);
const FLYING_BLACK: Paint = colour(34, 32, 38);
const WARIO_GOLD: Paint = colour(236, 172, 16);
const WALUIGI_VIOLET: Paint = colour(112, 40, 172);
const CHIMP_RED: Paint = colour(214, 40, 30);
const FIRE_GREEN: Paint = colour(40, 168, 52);

pub struct Swap {
    part: Part,
    to: Paint,
}

/// The parts a character's outfit changes in a player mode, the first that fits a pixel before the others.
fn listed(character: Character, mode: u16) -> Option<Vec<(Part, Paint)>> {
    use Character::*;
    use Paint::Stone;
    Some(match (character, mode) {
        // The top white, the rest in a strong colour of their own.
        (Wario, FIRE) => vec![(WARIO_YELLOW, WHITE), (WARIO_PURPLE, WARIO_GOLD)],
        (Waluigi, FIRE) => vec![(WALUIGI_PURPLE, WHITE), (WALUIGI_NAVY, WALUIGI_VIOLET)],
        (Daisy, FIRE) => vec![(DAISY_YELLOW, WHITE)],
        (Chimp, FIRE) => vec![(CHIMP_BLUE, WHITE), (CHIMP_PURPLE, CHIMP_RED), (CHIMP_YELLOW, CHIMP_RED)],
        (PrincessLuigi, FIRE) => vec![(PEACH_PINK, WHITE), (PEACH_DEEP, FIRE_GREEN), (LUIGI_GREEN, WHITE)],

        (Wario, BEE) => vec![(WARIO_YELLOW, BEE_YELLOW), (WARIO_PURPLE, BEE_BLACK), (WARIO_GREEN, BEE_BROWN)],
        (Waluigi, BEE) => vec![(WALUIGI_PURPLE, BEE_YELLOW), (WALUIGI_NAVY, BEE_BLACK), (WALUIGI_ORANGE, BEE_BROWN)],
        // Her dress is yellow already.
        (Daisy, BEE) => vec![(DAISY_YELLOW, BEE_BLACK), (DAISY_HEM, BEE_YELLOW), (DAISY_PUFFS, BEE_YELLOW)],
        (Peach, BEE) => vec![(PEACH_STRIPES[0], BEE_BLACK), (PEACH_STRIPES[1], BEE_BLACK), (PEACH_PINK, BEE_YELLOW), (PEACH_DEEP, BEE_BLACK)],
        (Rosalina, BEE) => vec![(ROSALINA_DEEP, BEE_BLACK), (ROSALINA_CYAN, BEE_YELLOW), (ROSALINA_TEAL, BEE_YELLOW)],
        (Chimp, BEE) => vec![(CHIMP_BLUE, BEE_YELLOW), (CHIMP_PURPLE, BEE_BLACK), (CHIMP_YELLOW, BEE_BLACK)],
        (Toad, BEE) => vec![(TOAD_WHITE, BEE_YELLOW)],
        (PrincessLuigi, BEE) => vec![(PEACH_PINK, BEE_YELLOW), (PEACH_DEEP, BEE_BLACK), (LUIGI_GREEN, BEE_YELLOW)],

        (Wario, CLOUD) => vec![(WARIO_YELLOW, WHITE), (WARIO_PURPLE, CLOUD_BLUE), (WARIO_GREEN, CLOUD_GREY)],
        (Waluigi, CLOUD) => vec![(WALUIGI_PURPLE, WHITE), (WALUIGI_NAVY, CLOUD_BLUE), (WALUIGI_ORANGE, CLOUD_GREY)],
        (Daisy, CLOUD) => vec![(DAISY_YELLOW, WHITE), (DAISY_HEM, CLOUD_BLUE), (DAISY_PUFFS, CLOUD_BLUE)],
        (Peach, CLOUD) => vec![(PEACH_PINK, WHITE), (PEACH_DEEP, CLOUD_BLUE)],
        (Rosalina, CLOUD) => vec![(ROSALINA_CYAN, WHITE), (ROSALINA_TEAL, CLOUD_BLUE)],
        (Chimp, CLOUD) => vec![(CHIMP_BLUE, WHITE), (CHIMP_PURPLE, CLOUD_BLUE), (CHIMP_YELLOW, CLOUD_BLUE)],
        (PrincessLuigi, CLOUD) => vec![(PEACH_PINK, WHITE), (PEACH_DEEP, CLOUD_BLUE), (LUIGI_GREEN, WHITE)],

        // Rock Mario's lower clothes are stone, and his top keeps its colour.
        (Wario, ROCK) => vec![(WARIO_PURPLE, Stone), (WARIO_GREEN, Stone)],
        (Waluigi, ROCK) => vec![(WALUIGI_NAVY, Stone), (WALUIGI_ORANGE, Stone)],
        (Daisy, ROCK) => vec![(DAISY_YELLOW, Stone), (DAISY_HEM, Stone), (DAISY_PUFFS, Stone)],
        (Peach, ROCK) => vec![(PEACH_PINK, Stone), (PEACH_DEEP, Stone)],
        (Rosalina, ROCK) => vec![(ROSALINA_CYAN, Stone), (ROSALINA_TEAL, Stone)],
        (Chimp, ROCK) => vec![(CHIMP_BLUE, Stone), (CHIMP_PURPLE, Stone), (CHIMP_YELLOW, Stone)],
        (Toad, ROCK) => vec![(TOAD_WHITE, Stone)],

        (Wario, FLYING) => vec![(WARIO_PURPLE, FLYING_BLACK), (WARIO_GREEN, FLYING_BLACK)],
        (Waluigi, FLYING) => vec![(WALUIGI_NAVY, FLYING_BLACK), (WALUIGI_ORANGE, FLYING_BLACK)],
        (Daisy, FLYING) => vec![(DAISY_YELLOW, FLYING_BLACK)],
        (Peach, FLYING) => vec![(PEACH_PINK, FLYING_BLACK)],
        (Rosalina, FLYING) => vec![(ROSALINA_TEAL, FLYING_BLACK), (ROSALINA_CYAN, FLYING_BLACK)],
        (Toad, FLYING) => vec![(TOAD_WHITE, FLYING_BLACK)],
        (PrincessLuigi, FLYING) => vec![(PEACH_PINK, FLYING_BLACK), (LUIGI_GREEN, FLYING_BLACK)],
        _ => return None,
    })
}

pub fn swaps(character: Character, mode: u16) -> Option<&'static [Swap]> {
    static ALL: OnceLock<HashMap<(u8, u16), Vec<Swap>>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let modes = [FIRE, BEE, CLOUD, ROCK, FLYING];
        let every = Character::OFFERED.into_iter().flat_map(|character| modes.map(|mode| (character, mode)));
        let made = every.filter_map(|(character, mode)| Some(((character.number(), mode), listed(character, mode)?)));
        made.map(|(key, list)| (key, list.into_iter().map(|(part, to)| Swap { part, to }).collect())).collect()
    });
    all.get(&(character.number(), mode)).map(Vec::as_slice)
}

pub fn has_stone(swaps: &[Swap]) -> bool {
    swaps.iter().any(|swap| swap.to == Paint::Stone)
}

impl Part {
    fn has(&self, (hue, saturation, brightness): (f32, f32, f32), (u, v): (f32, f32)) -> bool {
        let within = |[low, high]: [f32; 2], value: f32| (low..=high).contains(&value);
        let [left, top, right, bottom] = self.place;
        within(self.hue, hue)
            && within(self.saturation, saturation)
            && within(self.brightness, brightness)
            && within([left, right], u)
            && within([top, bottom], v)
    }
}

pub fn swap_pixel(px: Px, (x, y): (u32, u32), (width, height): (f32, f32), swaps: &[Swap], stone: &Stone) -> Px {
    let seen = hsv(px);
    let at = ((x as f32 + 0.5) / width, (y as f32 + 0.5) / height);
    let Some(swap) = swaps.iter().find(|swap| swap.part.has(seen, at)) else { return px };
    let shade = (seen.2 / swap.part.reference).min(1.15);
    let Paint::Colour(to) = swap.to else { return stone.pixel((x, y), shade, px[3]) };
    // Darker goes towards a fifth of the colour, brighter towards white.
    let [r, g, b] = to.map(f32::from).map(|c| byte(if shade <= 1.0 { c * (0.2 + 0.8 * shade) } else { c + (255.0 - c) * (shade - 1.0) / 0.15 * 0.5 }));
    [r, g, b, px[3]]
}
