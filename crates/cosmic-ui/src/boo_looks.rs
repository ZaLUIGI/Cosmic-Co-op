//! What a character's Boo looks like. Wario and Waluigi wear their caps, Toad and the Chimp lose Mario's tooth, and
//! the princesses are the Boo of the enemies with a face made up.

mod princess;

use sb4_settings::Character;

use crate::cmpr::cmpr_repaint;
use crate::emblem;
use crate::power_looks::hsv;

type Px = [u8; 4];

/// The princesses' Boo is the game's enemy, not Mario's with his nose.
pub fn is_princess(character: Character) -> bool {
    matches!(character, Character::Peach | Character::Daisy | Character::Rosalina)
}

/// Paints one of a Boo's textures for the character, from the colours the model came with.
pub fn paint(character: Character, name: &str, size: (usize, usize), data: &mut [u8]) {
    if let Some(expression) = name.strip_prefix("teresa.").and_then(|number| number.parse().ok()) {
        if is_princess(character) {
            princess::make_up(character, expression, size, data);
        }
    } else if name.starts_with("MarioCap") {
        paint_cap(character, size, data);
    } else if name == "TeresaMarioBody" {
        paint_body(character, size, data);
    } else if name.starts_with("TeresaMarioEye") && character == Character::Chimp {
        paint_glasses(size, data);
    }
}

fn paint_cap(character: Character, size: (usize, usize), data: &mut [u8]) {
    let cap = match character {
        Character::Wario => [255, 214, 20],
        Character::Waluigi => [120, 45, 185],
        _ => return,
    };
    cmpr_repaint(data, size.0, size.1, |_, _, px| recolour(px, cap));
    if character == Character::Wario {
        emblem::draw(data, size, &emblem::W, [40, 70, 210], Some([250; 3]));
        return;
    }
    let Some(oval) = emblem::draw(data, size, &emblem::GAMMA, [95, 30, 150], None) else { return };
    // The white his letter is on is yellow; the rest of the texture's white is on the Boo's face.
    cmpr_repaint(data, size.0, size.1, |x, y, px| {
        let (high, low) = (px[0].max(px[1]).max(px[2]), px[0].min(px[1]).min(px[2]));
        if oval.out(x as usize, y as usize) > 1.15 || high < 150 || high - low > 40 { px } else { shaded([255, 212, 30], f32::from(high) / 255.0, px[3]) }
    });
}

/// The red of Mario's cap or the green of Luigi's in another colour, as dark as it was.
fn recolour(px: Px, colour: [u8; 3]) -> Px {
    let (hue, saturation, brightness) = hsv(px);
    let is_caps = !(20.0..330.0).contains(&hue) || (75.0..=170.0).contains(&hue);
    if is_caps && brightness >= 0.12 && saturation >= 0.3 { shaded(colour, 0.35 + 0.75 * brightness, px[3]) } else { px }
}

fn shaded(colour: [u8; 3], light: f32, alpha: u8) -> Px {
    let [r, g, b] = colour.map(|c| (f32::from(c) * light).round().min(255.0) as u8);
    [r, g, b, alpha]
}

/// The one tooth and the nose, found by what parts of the texture the model shows there.
fn paint_body(character: Character, (width, height): (usize, usize), data: &mut [u8]) {
    const MOUTH: [u8; 3] = [232, 80, 122];
    const NOSE: [u8; 3] = [242, 150, 164];
    let toothless = matches!(character, Character::Toad | Character::Chimp);
    let pink_nose = matches!(character, Character::Wario | Character::Waluigi);
    if !toothless && !pink_nose {
        return;
    }
    cmpr_repaint(data, width, height, |x, y, px| {
        let (u, v) = ((x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32);
        let light = f32::from(px[0].max(px[1]).max(px[2])) / 247.0;
        let tooth = (0.34..=0.42).contains(&u) && (0.90..=0.98).contains(&v);
        // The tongue's tip takes some of its colour from the white next to it.
        let beside_tongue = u < 0.13 && v < 0.115;
        let nose = (0.435..=0.58).contains(&u) && v <= 0.165;
        match () {
            _ if toothless && tooth => shaded(MOUTH, light, px[3]),
            _ if toothless && beside_tongue => shaded(MOUTH, 1.0, px[3]),
            _ if pink_nose && nose => shaded(NOSE, light, px[3]),
            _ => px,
        }
    });
}

/// The Chimp's purple glasses on the eyes themselves, under the real ones.
fn paint_glasses((width, height): (usize, usize), data: &mut [u8]) {
    cmpr_repaint(data, width, height, |x, y, px| {
        let (x, y) = ((x as f32 + 0.5) * 64.0 / width as f32, (y as f32 + 0.5) * 64.0 / height as f32);
        let out = ((x - 32.5) / 17.0).hypot((y - 31.0) / 24.0);
        let shine = ((x - 27.0) / 4.0).hypot((y - 18.0) / 6.0);
        match () {
            _ if out > 1.0 => px,
            _ if out > 0.8 => [150, 90, 215, px[3]],
            _ if shine < 1.0 => [200, 170, 240, px[3]],
            _ => shaded([70, 30, 100], 0.75 + 0.25 * y / 64.0, px[3]),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_brothers_caps_take_the_colour_and_white_does_not() {
        let yellow = [255, 214, 20];
        for cap in [[220, 20, 20, 255], [20, 150, 30, 255]] {
            let [r, g, b, _] = recolour(cap, yellow);
            assert!(r > g && g > 4 * b, "{r} {g} {b}");
        }
        assert_eq!(recolour([250, 250, 250, 255], yellow), [250, 250, 250, 255]);
        assert_eq!(recolour([20, 20, 220, 255], yellow), [20, 20, 220, 255]);
    }

    #[test]
    fn marios_own_boo_stays_as_it_is() {
        let mut data = vec![0x5A; 64 * 64 / 2];
        let was = data.clone();
        for name in ["MarioCap", "TeresaMarioBody", "TeresaMarioEye.0", "teresa.0"] {
            paint(Character::PrincessLuigi, name, (64, 64), &mut data);
            paint(Character::Mario, name, (64, 64), &mut data);
        }
        assert_eq!(data, was);
    }
}
