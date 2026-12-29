//! A princess's Boo: the enemy's face without its worried brow and its fangs, with a thin brow in the colour of her
//! hair, a blush, and round the open eye a liner, lashes, a shadow and two sparkles.
//!
//! The model shows one eye and mirrors it: the middle of the face is the right edge of the texture. Places are for
//! a texture of 256 by 128.

use sb4_formats::gxtex;
use sb4_settings::Character;

use crate::cmpr::cmpr_repaint;
use crate::emblem::{along, mix};

type Px = [u8; 4];

const LINER: [u8; 3] = [22, 12, 26];
const SHADOW: [u8; 3] = [206, 150, 230];
const BLUSH: [u8; 3] = [250, 140, 172];
const MOUTH: [u8; 3] = [173, 0, 0];

const EYE: [f32; 2] = [213.5, 92.5];
const EYE_HALF: [f32; 2] = [15.0, 16.0];
/// The brow from its inner end over its peak to its tail.
const BROW: [[f32; 2]; 3] = [[236.0, 69.0], [214.0, 52.0], [190.0, 68.0]];
const BROW_STEPS: usize = 40;
/// Skin is brighter than this, and the old brow darker.
const BRIGHT: u8 = 226;
const OPEN: u32 = 0;

/// `expression` is the number of the texture: 0 has the eye open.
pub fn make_up(character: Character, expression: u32, (width, height): (usize, usize), data: &mut [u8]) {
    let Some(rgba) = gxtex::decode(gxtex::CMPR, width as u32, height as u32, data, None) else { return };
    let mut face = Face { pixels: rgba.chunks_exact(4).map(|px| px.try_into().unwrap()).collect(), width, height, open: expression == OPEN };
    face.remove_brow();
    let hair = match character {
        Character::Daisy => [140, 64, 28],
        Character::Rosalina => [104, 90, 112],
        _ => [120, 72, 36],
    };
    let brow: Vec<[f32; 2]> = (0..=BROW_STEPS).map(|i| on_brow(i as f32 / BROW_STEPS as f32)).collect();
    cmpr_repaint(data, width, height, |x, y, _| face.made_up(x as usize, y as usize, &brow, hair));
}

fn on_brow(t: f32) -> [f32; 2] {
    let shares = [(1.0 - t) * (1.0 - t), 2.0 * (1.0 - t) * t, t * t];
    std::array::from_fn(|i| shares.iter().zip(BROW).map(|(share, end)| share * end[i]).sum())
}

fn bright(px: Px) -> u8 {
    px[0].max(px[1]).max(px[2])
}

/// How far out of the eye a place is: 1 at its rim.
fn out_of_eye([x, y]: [f32; 2]) -> f32 {
    ((x - EYE[0]) / EYE_HALF[0]).hypot((y - EYE[1]) / EYE_HALF[1])
}

struct Face {
    pixels: Vec<Px>,
    width: usize,
    height: usize,
    open: bool,
}

impl Face {
    fn place(&self, x: usize, y: usize) -> [f32; 2] {
        [(x as f32 + 0.5) * 256.0 / self.width as f32, (y as f32 + 0.5) * 128.0 / self.height as f32]
    }

    /// The old brow and what is within two pixels of it take the colours of the skin around.
    fn remove_brow(&mut self) {
        let is_brow: Vec<bool> = (0..self.pixels.len()).map(|i| self.is_old_brow(i)).collect();
        let reach = ((self.width as f32 / 128.0).round() as isize).max(1);
        let near = |i: usize| {
            let mut around = (-reach..=reach).flat_map(|dy| (-reach..=reach).map(move |dx| (dx, dy)));
            around.any(|by| self.beside(i, by).is_some_and(|other| is_brow[other]))
        };
        let gone: Vec<bool> = (0..self.pixels.len()).map(near).collect();
        let filled = (0..self.pixels.len()).map(|i| if gone[i] { self.skin_around(i, &gone).unwrap_or(self.pixels[i]) } else { self.pixels[i] }).collect();
        self.pixels = filled;
    }

    fn is_old_brow(&self, i: usize) -> bool {
        let at = self.place(i % self.width, i / self.width);
        let lowest = if self.open { 86.0 } else { 80.0 };
        let on_eye = self.open && out_of_eye(at).powi(2) < 0.85;
        at[0] >= 140.0 && (40.0..=lowest).contains(&at[1]) && !on_eye && bright(self.pixels[i]) < BRIGHT
    }

    fn beside(&self, i: usize, (dx, dy): (isize, isize)) -> Option<usize> {
        let (x, y) = ((i % self.width).checked_add_signed(dx)?, (i / self.width).checked_add_signed(dy)?);
        (x < self.width && y < self.height).then_some(y * self.width + x)
    }

    /// The nearest skin in eight directions, the nearer the more it counts.
    fn skin_around(&self, i: usize, gone: &[bool]) -> Option<Px> {
        let mut sum = [0.0; 3];
        let mut total = 0.0;
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let ahead = (1..24).map_while(|step| Some((step, self.beside(i, (dx * step, dy * step))?)));
            let Some((step, found)) = ahead.into_iter().find(|&(_, other)| !gone[other]) else { continue };
            // The eye is no skin.
            if bright(self.pixels[found]) < BRIGHT {
                continue;
            }
            let share = 1.0 / (step as f32 * if dx != 0 && dy != 0 { 1.414 } else { 1.0 });
            (0..3).for_each(|k| sum[k] += f32::from(self.pixels[found][k]) * share);
            total += share;
        }
        let [r, g, b] = sum.map(|part| (part / total).round() as u8);
        (total > 0.0).then_some([r, g, b, self.pixels[i][3]])
    }

    fn made_up(&self, x: usize, y: usize, brow: &[[f32; 2]], hair: [u8; 3]) -> Px {
        let (px, at) = (self.pixels[y * self.width + x], self.place(x, y));
        // Only the fangs show this corner.
        if (95.0..=114.0).contains(&at[0]) && at[1] <= 9.0 {
            return [MOUTH[0], MOUTH[1], MOUTH[2], px[3]];
        }
        if let Some(share) = brow_share(at, brow) {
            return mix(px, hair, share);
        }
        if let Some(painted) = self.open.then(|| around_open_eye(px, at)).flatten() {
            return painted;
        }
        let blush = ((at[0] - 192.0) / 17.0).hypot((at[1] - 113.0) / 10.0);
        if blush < 1.0 && bright(px) >= 200 { mix(px, BLUSH, (1.0 - blush) * 0.6) } else { px }
    }
}

/// How much of a place the brow covers. It thins towards its tail.
fn brow_share(at: [f32; 2], brow: &[[f32; 2]]) -> Option<f32> {
    if !(186.0..240.0).contains(&at[0]) || !(50.0..74.0).contains(&at[1]) {
        return None;
    }
    let pieces = brow.windows(2).enumerate().map(|(i, piece)| {
        let (away, t) = along(at, piece[0], piece[1]);
        (away, (i as f32 + t) / BROW_STEPS as f32)
    });
    let (away, t) = pieces.min_by(|a, b| a.0.total_cmp(&b.0))?;
    let thick = 2.1 - 1.3 * t;
    (away < thick).then(|| ((thick - away) * 1.5).min(1.0))
}

/// The sparkles, the liner with its wing, the lashes and the shadow; the eye itself stays.
fn around_open_eye(px: Px, at: [f32; 2]) -> Option<Px> {
    let [x, y] = at;
    if (x - 218.5).hypot(y - 86.0) < 3.6 || (x - 209.0).hypot(y - 100.0) < 1.9 {
        return Some([255, 255, 255, px[3]]);
    }
    let out = out_of_eye(at);
    // From straight up; outwards is negative.
    let angle = (x - EYE[0]).atan2(EYE[1] - y);
    let on_rim = y < EYE[1] + 2.0 && (0.9..1.1 + 0.06 * (-angle).max(0.0)).contains(&out);
    let corner = EYE[0] - EYE_HALF[0];
    let (from_wing, t) = along(at, [EYE[0] - EYE_HALF[0] * 0.98, EYE[1] - 3.0], [corner - 6.0, EYE[1] - 8.0]);
    if on_rim || from_wing < 1.4 - t * 0.8 || on_lash(at) {
        return Some([LINER[0], LINER[1], LINER[2], px[3]]);
    }
    if out < 1.0 || bright(px) < 200 {
        return Some(px);
    }
    let shadowed = y < EYE[1] - 4.0 && out < 1.55;
    shadowed.then(|| mix(px, SHADOW, ((1.55 - out) * 1.6).min(1.0) * ((EYE[1] - 4.0 - y) / 8.0).min(1.0) * 0.6))
}

fn on_lash(at: [f32; 2]) -> bool {
    [-80.0f32, -58.0, -36.0].into_iter().any(|degrees| {
        let (angle, tip) = (degrees.to_radians(), degrees.to_radians() * 1.35);
        let root = [EYE[0] + EYE_HALF[0] * 1.06 * angle.sin(), EYE[1] - EYE_HALF[1] * 1.06 * angle.cos()];
        let (away, t) = along(at, root, [root[0] + tip.sin() * 8.5, root[1] - tip.cos() * 8.5]);
        away + t * 0.7 < 1.2
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(open: bool, colour: impl Fn(usize, usize) -> u8) -> Face {
        let pixels = (0..256 * 128).map(|i| { let c = colour(i % 256, i / 256); [c, c, c, 255] }).collect();
        Face { pixels, width: 256, height: 128, open }
    }

    #[test]
    fn the_old_brow_gives_way_to_skin() {
        let mut face = face(true, |x, y| if (60..64).contains(&y) && (190..236).contains(&x) { 40 } else { 240 });
        face.remove_brow();
        assert!(face.pixels.iter().all(|px| px[0] == 240));
    }

    #[test]
    fn the_brow_the_lashes_and_the_blush_are_painted() {
        let face = face(true, |_, _| 240);
        let brow: Vec<[f32; 2]> = (0..=BROW_STEPS).map(|i| on_brow(i as f32 / BROW_STEPS as f32)).collect();
        let at = |x, y| face.made_up(x, y, &brow, [120, 72, 36]);
        assert_eq!(at(236, 68)[..3], [120, 72, 36]);
        assert_eq!(at(198, 90)[..3], LINER);
        assert!(at(192, 113)[1] < 200);
        assert_eq!(at(20, 60), [240, 240, 240, 255]);
    }
}
