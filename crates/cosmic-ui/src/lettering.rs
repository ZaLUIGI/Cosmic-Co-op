//! Words set like the hand-placed letters of the game's logo: each turned and lifted a little.

use std::path::{Path, PathBuf};

use ab_glyph::{Font, FontVec, PxScale, VariableFont, point};

use crate::image::Plane;

const TURNS: [f32; 12] = [-4.0, 3.0, -2.0, 4.0, -3.0, 2.0, 0.0, 3.0, -4.0, 2.0, -3.0, 4.0];
const LIFTS: [f32; 12] = [0.0, -3.0, 2.0, -2.0, 3.0, -1.0, 0.0, -2.0, 3.0, 0.0, -3.0, 1.0];
/// Degrees per step of `TURNS`.
const TURN_STEP: f32 = 1.5;
/// Share of the capitals' height per step of `LIFTS`.
const LIFT_STEP: f32 = 3.2 / 128.0;
/// Letters stand a little closer than the font asks for.
const SPACING: f32 = 0.94;
const WORD_SPACE: f32 = 0.6;

/// The first bold system font there is.
pub fn system_font() -> Option<(PathBuf, Vec<u8>)> {
    let windows = std::env::var_os("WINDIR").map(|dir| Path::new(&dir).join("Fonts"));
    let windows = ["ariblk.ttf", "seguibl.ttf", "impact.ttf", "arialbd.ttf"].into_iter().filter_map(|name| Some(windows.as_ref()?.join(name)));
    let others = [
        "/System/Library/Fonts/Supplemental/Arial Black.ttf",
        "/Library/Fonts/Arial Black.ttf",
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        "/usr/share/fonts/truetype/msttcorefonts/Arial_Black.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
        "/system/fonts/Roboto-Regular.ttf",
    ];
    windows.chain(others.into_iter().map(PathBuf::from)).find_map(|path| Some((path.clone(), std::fs::read(path).ok()?)))
}

/// Draws `text` centred across `out`, its capitals `cap` pixels high with their top at `top`.
pub fn draw(font: Vec<u8>, text: &str, cap: f32, top: f32, out: &mut Plane) -> Option<()> {
    let mut font = FontVec::try_from_vec(font).ok()?;
    // Android's Roboto is every weight in one file; a font of one weight has nothing to set.
    font.set_variation(b"wght", 900.0);
    let capital = font.outline(font.glyph_id('H'))?.bounds;
    let scale = cap / capital.min.y.max(capital.max.y);
    let size = PxScale::from(scale * font.height_unscaled());
    let advance = |letter| font.h_advance_unscaled(font.glyph_id(letter)) * scale;

    let width: f32 = text.chars().map(|letter| advance(letter) * SPACING).sum();
    let mut pen = (out.w as f32 - width) / 2.0;
    for (i, letter) in text.chars().enumerate() {
        if letter == ' ' {
            pen += advance(letter) * WORD_SPACE;
            continue;
        }
        if let Some(glyph) = font.outline_glyph(font.glyph_id(letter).with_scale_and_position(size, point(0.0, 0.0))) {
            let bounds = glyph.px_bounds();
            let mut cover = Plane::new(bounds.width() as usize, bounds.height() as usize);
            glyph.draw(|x, y, value| cover.set(x as usize, y as usize, value.min(1.0)));
            let base = top + cap + LIFTS[i % LIFTS.len()] * LIFT_STEP * cap;
            let corner = [pen + bounds.min.x, base + bounds.min.y];
            let centre = [pen + advance(letter) / 2.0, base - cap / 2.0];
            stamp(&cover, corner, centre, (TURNS[i % TURNS.len()] * TURN_STEP).to_radians(), out);
        }
        pen += advance(letter) * SPACING;
    }
    Some(())
}

/// Draws a letter whose top left is at `corner`, turned anticlockwise about `centre`.
fn stamp(cover: &Plane, corner: [f32; 2], centre: [f32; 2], turn: f32, out: &mut Plane) {
    let (sin, cos) = turn.sin_cos();
    let reach = (cover.w as f32).hypot(cover.h as f32) + 4.0;
    let span = |centre: f32, most: usize| (centre - reach).max(0.0) as usize..((centre + reach) as usize + 1).min(most);
    for y in span(centre[1], out.h) {
        for x in span(centre[0], out.w) {
            let (dx, dy) = (x as f32 + 0.5 - centre[0], y as f32 + 0.5 - centre[1]);
            let value = cover.sample(centre[0] + dx * cos - dy * sin - corner[0], centre[1] + dx * sin + dy * cos - corner[1]);
            let pixel = &mut out.v[y * out.w + x];
            *pixel = pixel.max(value);
        }
    }
}
