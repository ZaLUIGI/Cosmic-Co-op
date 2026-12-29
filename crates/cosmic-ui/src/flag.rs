//! A checkpoint flag that has been taken, in the character's colour with their emblem, as the flags of Super Mario
//! 3D World. The game has two, Mario's M on red and Luigi's L on green.

use sb4_settings::{Character, Portrait, YoshiColour};

use crate::character_icon::{Icon, Icons};
use crate::cmpr::cmpr_repaint;
use crate::emblem::{self, Glyph, Oval, mix};

const PEACH: &[u8] = include_bytes!("../../../costumes/flags/peach.tga");
const DAISY: &[u8] = include_bytes!("../../../costumes/flags/daisy.tga");
const ROSALINA: &[u8] = include_bytes!("../../../costumes/flags/rosalina.tga");
const YOSHI: &[u8] = include_bytes!("../../../costumes/flags/yoshi.tga");
const TOADS: [&[u8]; 5] = [
    include_bytes!("../../../costumes/flags/toad0.tga"),
    include_bytes!("../../../costumes/flags/toad1.tga"),
    include_bytes!("../../../costumes/flags/toad2.tga"),
    include_bytes!("../../../costumes/flags/toad3.tga"),
    include_bytes!("../../../costumes/flags/toad4.tga"),
];

/// The flag's textures that have a letter.
const TAKEN: [&str; 2] = ["Flag.1", "Flag.2"];
/// The white circle the letter is in, in a texture of 128 by 128.
const CIRCLE: Oval = Oval { middle: [62.5, 63.5], half: [43.5, 43.5] };

enum Emblem {
    Letter(&'static Glyph, [u8; 3]),
    /// A picture, how much smaller than the circle it is, and how far out it goes.
    Picture(Icon, f32, f32),
}

/// Yoshi's egg, with spots of his colour.
fn egg(colour: YoshiColour) -> Icon {
    let mut egg = Icon::from_tga(YOSHI).unwrap_or_default();
    if colour != YoshiColour::Green {
        for px in &mut egg.px {
            let [r, g, b] = [px[0], px[1], px[2]].map(u32::from);
            if g > r + 30 && g > b + 30 {
                let [r, g, b] = colour.rgb().map(|part| (u32::from(part) * g / 190).min(255) as u8);
                *px = [r, g, b, px[3]];
            }
        }
    }
    egg
}

/// What a character's flags look like.
pub struct Flag {
    cloth: [u8; 3],
    emblem: Emblem,
}

impl Flag {
    /// None where the game's own is right.
    pub fn of(who: Portrait, icons: Option<&Icons>) -> Option<Flag> {
        let picture = |file| Emblem::Picture(Icon::from_tga(file).unwrap_or_default(), 1.0, 1.0);
        let (cloth, emblem) = match who.character {
            Character::Wario => ([250, 205, 20], Emblem::Letter(&emblem::W, [40, 70, 210])),
            Character::Waluigi => ([110, 40, 170], Emblem::Letter(&emblem::GAMMA, [110, 40, 170])),
            Character::PrincessLuigi => ([240, 120, 175], Emblem::Letter(&emblem::L, [30, 150, 50])),
            Character::Toad => ([40, 90, 230], picture(TOADS[usize::from(who.toad.number()).min(TOADS.len() - 1)])),
            Character::Peach => ([240, 120, 175], picture(PEACH)),
            Character::Daisy => ([250, 150, 10], picture(DAISY)),
            Character::Rosalina => ([40, 200, 210], picture(ROSALINA)),
            Character::Yoshi => (who.yoshi.rgb(), Emblem::Picture(egg(who.yoshi), 1.0, 1.0)),
            Character::Chimp => ([150, 95, 50], Emblem::Picture(icons.map(Icons::chimps).unwrap_or_default(), 1.5, 0.92)),
            _ => return None,
        };
        Some(Flag { cloth, emblem })
    }

    /// Paints one of the flag's textures.
    pub fn paint(&self, name: &str, size: (usize, usize), data: &mut [u8]) {
        if !TAKEN.contains(&name) {
            return;
        }
        cmpr_repaint(data, size.0, size.1, |_, _, px| {
            let (high, low) = (px[0].max(px[1]).max(px[2]), px[0].min(px[1]).min(px[2]));
            let [r, g, b] = self.cloth.map(|c| (f32::from(c) * f32::from(high) / 255.0) as u8);
            if high - low < 60 { px } else { [r, g, b, px[3]] }
        });
        let scale = [size.0 as f32 / 128.0, size.1 as f32 / 128.0];
        let circle = Oval { middle: [CIRCLE.middle[0] * scale[0], CIRCLE.middle[1] * scale[1]], half: [CIRCLE.half[0] * scale[0], CIRCLE.half[1] * scale[1]] };
        match &self.emblem {
            Emblem::Letter(glyph, ink) => emblem::draw_in(data, size, circle, Some(glyph), *ink, None),
            Emblem::Picture(picture, smaller, reach) => {
                emblem::draw_in(data, size, circle, None, [0; 3], None);
                cmpr_repaint(data, size.0, size.1, |x, y, px| {
                    let shown = if circle.out(x as usize, y as usize) > *reach { None } else { picture.on(circle, *smaller, [x, y]) };
                    shown.map_or(px, |[r, g, b, a]| mix(px, [r, g, b], f32::from(a) / 255.0))
                });
            }
        }
    }
}

impl Icon {
    /// The pixel that lies over a place of the texture when the picture is laid on a circle.
    fn on(&self, circle: Oval, smaller: f32, at: [u32; 2]) -> Option<[u8; 4]> {
        let across = |i: usize, size: usize| {
            let from = ((at[i] as f32 + 0.5 - circle.middle[i]) / circle.half[i] * smaller + 1.0) / 2.0;
            (0.0..1.0).contains(&from).then_some((from * size as f32) as usize)
        };
        self.px.get(across(1, self.h)? * self.w + across(0, self.w)?).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_formats::gxtex;

    fn flag(who: Character) -> impl Fn(usize, usize) -> [u8; 3] {
        let mut data = vec![0; 128 * 128 / 2];
        let circle = CIRCLE;
        cmpr_repaint(&mut data, 128, 128, |x, y, _| if circle.out(x as usize, y as usize) < 1.0 { [250, 250, 250, 255] } else { [255, 0, 0, 255] });
        if let Some(flag) = Flag::of(who.into(), None) {
            flag.paint("Flag.1", (128, 128), &mut data);
        }
        let rgba = gxtex::decode(gxtex::CMPR, 128, 128, &data, None).unwrap();
        move |x, y| rgba[(y * 128 + x) * 4..][..3].try_into().unwrap()
    }

    #[test]
    fn an_eggs_spots_are_the_yoshis_colour() {
        let greens = |colour| egg(colour).px.iter().filter(|px| px[1] > px[0].saturating_add(30) && px[1] > px[2].saturating_add(30)).count();
        assert!(greens(YoshiColour::Green) > 0);
        assert_eq!(greens(YoshiColour::Red), 0);
    }

    #[test]
    fn the_cloth_and_the_letter_are_the_characters() {
        let wario = flag(Character::Wario);
        assert!(wario(4, 4)[0] > 230 && wario(4, 4)[1] > 180, "{:?}", wario(4, 4));
        assert!(wario(62, 59)[2] > 180 && wario(62, 59)[0] < 90, "{:?}", wario(62, 59));
        assert_eq!(flag(Character::Mario)(4, 4), [255, 0, 0]);
    }

    #[test]
    fn every_picture_is_there() {
        for who in [Character::Peach, Character::Daisy, Character::Rosalina, Character::Toad] {
            let at = flag(who);
            assert!((40..90).any(|x| at(x, 63) != at(4, 4) && at(x, 63).iter().any(|&c| c < 200)), "{who:?}");
        }
    }
}
