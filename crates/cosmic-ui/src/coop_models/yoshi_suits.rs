//! Yoshi's skin with each power-up: his textures, pixel by pixel.

use sb4_settings::YoshiColour;

use super::paint::{green_to, yoshi_paint};

const STAR: u16 = 1;
const FIRE: u16 = 2;
const ICE: u16 = 3;
const BEE: u16 = 4;
const SPRING: u16 = 5;
const BOO: u16 = 6;
const FLYING: u16 = 7;
const CLOUD: u16 = 12;
const ROCK: u16 = 13;

/// Where a bee is brown on his body's texture, a bit for each pixel, row by row.
const STRIPES: &[u8] = include_bytes!("bee_stripes.bin");
const STRIPES_WIDE: u32 = 256;

/// How far along the rainbow each place of his is, in 255ths: a row of numbers after another, for each second pixel of
/// his body's texture, then for each pixel of his hands'.
const RAINBOW_PLACES: &[u8] = include_bytes!("rainbow_places.bin");
const BODY_PLACES: (u32, u32) = (128, 64);
const HAND_PLACES: (u32, u32) = (64, 64);

type Rgb = [u8; 3];

/// The colours of a form's skin. What has none stays the game's.
struct Skin {
    /// His green; none is the player's own colour.
    body: Option<Rgb>,
    hands: Option<Rgb>,
    belly: Rgb,
    shoes: Option<Rgb>,
    soles: Option<Rgb>,
    /// The saddle and the crest.
    shell: Option<Rgb>,
}

const WHITE: Rgb = [255, 255, 255];
const PLAIN: Skin = Skin { body: None, hands: None, belly: WHITE, shoes: None, soles: None, shell: None };

fn skin(form: u16) -> Option<Skin> {
    let same = |body: Rgb| Skin { body: Some(body), hands: Some(body), ..PLAIN };
    Some(match form {
        STAR => Skin { shoes: Some([250, 200, 40]), shell: Some([250, 200, 40]), ..PLAIN },
        FIRE => Skin { belly: [255, 246, 224], shoes: Some([216, 35, 27]), ..same([244, 241, 234]) },
        ICE => Skin { belly: [238, 250, 255], shoes: Some([63, 143, 224]), soles: Some(WHITE), shell: Some([63, 143, 224]), ..same([130, 206, 252]) },
        BEE => Skin { hands: Some(BROWN), belly: [255, 241, 207], shoes: Some(BROWN), shell: Some([240, 170, 20]), ..same([255, 194, 28]) },
        SPRING => Skin { shoes: Some([45, 111, 210]), shell: Some([45, 111, 210]), ..PLAIN },
        BOO => Skin { belly: [232, 228, 252], shoes: Some([206, 200, 242]), shell: Some([168, 160, 222]), ..same([206, 200, 242]) },
        FLYING => Skin { hands: Some([211, 32, 42]), belly: [255, 243, 220], shoes: Some([211, 32, 42]), ..same([38, 34, 46]) },
        CLOUD => Skin { shoes: Some([120, 200, 245]), soles: Some(WHITE), shell: Some([235, 246, 255]), ..same([176, 214, 250]) },
        ROCK => Skin { belly: [226, 210, 186], shoes: Some([112, 92, 76]), soles: Some([150, 128, 108]), shell: Some([96, 72, 56]), ..same([176, 152, 124]) },
        _ => return None,
    })
}

const BROWN: Rgb = [66, 40, 24];

/// A pixel of the texture called `name`, `px`, for a form of a Yoshi in `colour`.
pub fn suit_paint(name: &str, colour: YoshiColour, form: u16, (x, y): (u32, u32), px: [u8; 4]) -> [u8; 4] {
    let own = || if colour == YoshiColour::Green { px } else { yoshi_paint(px, colour) };
    let Some(skin) = skin(form) else { return own() };
    let is = |texture: &str| name.eq_ignore_ascii_case(texture);
    let painted = if is("YoshiGreen") {
        let body = if form == BEE && is_striped(x, y) { Some(BROWN) } else { skin.body };
        body.map_or_else(own, |body| green_to(px, body))
    } else if is("YoshiHand") {
        skin.hands.map_or_else(own, |hands| green_to(px, hands))
    } else if is("YoshiWhite") {
        shaded(px, skin.belly, 255.0)
    } else if is("YoshiShoes") {
        let is_sole = px[0] > 180 && px[1] > 150;
        let (colour, brightness) = if is_sole { (skin.soles, 245.0) } else { (skin.shoes, 225.0) };
        colour.map_or(px, |colour| shaded(px, colour, brightness))
    } else if is("YoshiEtc") {
        let is_red = u32::from(px[0]) * 5 > u32::from(px[1]) * 8 && px[0] > 40;
        skin.shell.filter(|_| is_red).map_or(px, |shell| shaded(px, shell, 215.0))
    } else {
        own()
    };
    if form == ROCK && (is("YoshiGreen") || is("YoshiHand") || is("YoshiShoes")) { cracked(painted, x, y) } else { painted }
}

/// How far along the rainbow a pixel of the texture called `name` is, from 0 to 1; none where there is no rainbow.
pub fn rainbow_place(name: &str, (x, y): (u32, u32)) -> Option<f32> {
    let is = |texture: &str| name.eq_ignore_ascii_case(texture);
    let (first, wide, x, y) = if is("YoshiGreen") {
        (0, BODY_PLACES.0, x / 2, y / 2)
    } else if is("YoshiHand") {
        (BODY_PLACES.0 * BODY_PLACES.1, HAND_PLACES.0, x, y)
    } else {
        return None;
    };
    RAINBOW_PLACES.get((first + y * wide + x) as usize).map(|&place| f32::from(place) / 255.0)
}

fn is_striped(x: u32, y: u32) -> bool {
    let bit = y * STRIPES_WIDE + x;
    x < STRIPES_WIDE && STRIPES.get(bit as usize / 8).is_some_and(|byte| byte >> (7 - bit % 8) & 1 != 0)
}

/// `colour` as light or dark as the pixel is against the brightest of its texture.
fn shaded(px: [u8; 4], colour: Rgb, brightest: f32) -> [u8; 4] {
    let shade = f32::from(px[0].max(px[1]).max(px[2])) / brightest;
    let [r, g, b] = colour.map(|part| (f32::from(part) * shade).round().min(255.0) as u8);
    [r, g, b, px[3]]
}

/// Stone: grains, and dark cracks where two of the scattered points are as near.
fn cracked(px: [u8; 4], x: u32, y: u32) -> [u8; 4] {
    const CELL: i32 = 24;
    let (x, y) = (x as i32, y as i32);
    let (mut nearest, mut next) = (f32::MAX, f32::MAX);
    for cy in y / CELL - 1..=y / CELL + 1 {
        for cx in x / CELL - 1..=x / CELL + 1 {
            let [jx, jy] = [scatter(cx, cy, 1), scatter(cx, cy, 2)].map(|part| part * CELL as f32);
            let (dx, dy) = ((cx * CELL - x) as f32 + jx, (cy * CELL - y) as f32 + jy);
            let far = dx.hypot(dy);
            if far < nearest {
                (nearest, next) = (far, nearest);
            } else {
                next = next.min(far);
            }
        }
    }
    let crack = ((next - nearest) / 2.2).clamp(0.45, 1.0);
    let grain = 0.88 + 0.2 * scatter(x / 3, y / 3, 3);
    let [r, g, b] = [px[0], px[1], px[2]].map(|part| (f32::from(part) * crack * grain).min(255.0) as u8);
    [r, g, b, px[3]]
}

/// A number from 0 to 1 that is the same each time for a place.
fn scatter(x: i32, y: i32, seed: i32) -> f32 {
    let mut n = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ seed.wrapping_mul(1_274_126_177)) as u32;
    n = (n ^ n >> 13).wrapping_mul(1_274_126_177);
    f32::from((n >> 16) as u16) / 65535.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREEN: [u8; 4] = [51, 171, 45, 255];

    #[test]
    fn a_form_without_a_skin_changes_nothing() {
        assert_eq!(suit_paint("YoshiGreen", YoshiColour::Green, 0, (3, 4), GREEN), GREEN);
        assert_eq!(suit_paint("YoshiGreen", YoshiColour::Green, SPRING, (3, 4), GREEN), GREEN);
    }

    #[test]
    fn a_copys_texture_is_painted_too() {
        for name in ["YoshiHand", "yoshiHand"] {
            let [r, g, b, _] = suit_paint(name, YoshiColour::Blue, FLYING, (0, 0), GREEN);
            assert!(r > g && r > b, "{name}");
        }
    }

    #[test]
    fn a_bee_has_both_its_colours_on_its_body() {
        assert_eq!(STRIPES.len(), 256 * 128 / 8);
        let brown = (0..128).flat_map(|y| (0..256).map(move |x| (x, y))).filter(|&(x, y)| is_striped(x, y)).count();
        assert!((1000..20000).contains(&brown), "{brown}");
    }

    #[test]
    fn the_rainbow_has_a_place_for_each_pixel() {
        let size = BODY_PLACES.0 * BODY_PLACES.1 + HAND_PLACES.0 * HAND_PLACES.1;
        assert_eq!(RAINBOW_PLACES.len(), size as usize);
        assert!(rainbow_place("yoshiGreen", (255, 127)).is_some() && rainbow_place("YoshiHand", (63, 63)).is_some());
        assert_eq!(rainbow_place("YoshiShoes", (0, 0)), None);
    }

    #[test]
    fn the_eyes_stay_as_they_are() {
        for form in [FIRE, ICE, BEE, BOO, FLYING, CLOUD, ROCK] {
            assert_eq!(suit_paint("YoshiEye.0", YoshiColour::Green, form, (9, 9), [40, 40, 200, 255]), [40, 40, 200, 255]);
        }
    }
}
