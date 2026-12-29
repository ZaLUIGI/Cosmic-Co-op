//! The Cosmic Co-op logo: the game's own title logo made smaller, with "COSMIC CO-OP" beneath it
//! in the style of its "2". Everything that plays over the logo moves with it.

use std::path::Path;

use sb4_assets::archive::Archive;

use crate::image::{Plane, Rgba, over};
use crate::lettering;
use crate::patch::{layout_panes, pane_place, set_pane_place};
use crate::texture::{self, Texture};

const WORDS: &str = "COSMIC CO-OP";
const WIDTH: usize = 440;
const HEIGHT: usize = 216;
/// How much smaller the game's logo gets.
const SCALE: f32 = 0.68;

/// The letters are drawn this many times larger, then reduced.
const FINE: usize = 4;
const CAPITALS: f32 = 32.0;
const TOP: f32 = 153.0;
const DEPTH: usize = 9;

/// A pixel of the sparkles' mask is the logo's pixel plus this.
const MASK_OFFSET: [f32; 2] = [37.0, 9.0];
/// A pixel of the light that runs over GALAXY is the logo's pixel minus this.
const LIGHT_OFFSET: [f32; 2] = [89.0, 110.0];

const OUTLINE: [f32; 3] = [0.35, 0.02, 0.02];
const INNER_LINE: [f32; 3] = [0.45, 0.05, 0.03];

/// Where the game's logo goes on the new picture.
#[derive(Clone, Copy)]
struct Placement {
    x: f32,
}

impl Placement {
    fn moved(self, [x, y]: [f32; 2]) -> [f32; 2] {
        [self.x + SCALE * x, SCALE * y]
    }

    fn original(self, [x, y]: [f32; 2]) -> [f32; 2] {
        [(x - self.x) / SCALE, y / SCALE]
    }
}

/// The logo by itself, made from the game in `files`.
pub fn picture(files: &Path) -> Result<Rgba, String> {
    let (_, font) = lettering::system_font().ok_or("no bold system font for the logo")?;
    let mut archive = std::fs::read(files.join("LayoutData/TitleLogo.arc")).ok().and_then(Archive::open).ok_or("TitleLogo.arc cannot be read")?;
    apply(&mut archive, font)
}

/// Puts the logo into `LayoutData/TitleLogo.arc`. Returns its picture.
pub fn apply(archive: &mut Archive, font: Vec<u8>) -> Result<Rgba, String> {
    let find = |name: &str, w: usize, h: usize, format: u32| {
        let file = archive.find_suffix(name)?.clone();
        let texture = Texture::find(archive.bytes(&file))?;
        ((texture.w, texture.h, texture.format) == (w, h, format)).then_some((file, texture))
    };
    let unknown = "TitleLogo.arc does not have the expected pictures";
    let (logo_file, logo) = find("timg/MyTitleLogo.tpl", WIDTH, HEIGHT, texture::RGB5A3).ok_or(unknown)?;
    let (mask_file, mask) = find("timg/MyTitleMask.tpl", 512, 256, texture::I4).ok_or(unknown)?;
    let (light_file, light) = find("timg/MyTitleSpeculum.tpl", 224, 48, texture::I8).ok_or(unknown)?;
    let layout = archive.find_suffix("blyt/TitleLogo.brlyt").ok_or(unknown)?.clone();

    let w = (WIDTH as f32 * SCALE).round() as usize;
    let h = (HEIGHT as f32 * SCALE).round() as usize;
    let place = Placement { x: ((WIDTH - w) / 2) as f32 };
    let small = logo.read_colours(archive.bytes(&logo_file)).resized(w, h);
    let mut picture = Rgba::new(WIDTH, HEIGHT);
    for (y, row) in small.p.chunks(w).enumerate() {
        picture.p[y * WIDTH + place.x as usize..][..w].copy_from_slice(row);
    }

    let mut letters = Plane::new(WIDTH * FINE, HEIGHT * FINE);
    let fine = FINE as f32;
    lettering::draw(font, WORDS, CAPITALS * fine, TOP * fine, &mut letters).ok_or("the logo's letters could not be drawn")?;
    let faces = lay_reduced(&mut picture, &paint_letters(&letters), &letters);
    logo.write_colours(archive.bytes_mut(&logo_file), &picture);

    let old = mask.read_plane(archive.bytes(&mask_file));
    let new = moved_plane(&old, place, MASK_OFFSET, |at| faces.sample(at[0], at[1]));
    mask.write_plane(archive.bytes_mut(&mask_file), &new);
    let old = light.read_plane(archive.bytes(&light_file));
    let new = moved_plane(&old, place, LIGHT_OFFSET.map(|v| -v), |_| 0.0);
    light.write_plane(archive.bytes_mut(&light_file), &new);

    move_panes(archive.bytes_mut(&layout), place);
    Ok(picture)
}

/// The letters' colours: a red to yellow face with a silver rim and a grey side.
fn paint_letters(letters: &Plane) -> Rgba {
    let fine = FINE as f32;
    let rim = letters.grown((3.5 * fine) as usize);
    let depth = DEPTH * FINE;
    let mut side = Plane::new(letters.w, letters.h);
    for k in (1..=depth).step_by(2) {
        let (dx, dy) = (k / 4, k);
        for y in dy..side.h {
            for x in dx..side.w {
                let value = rim.v[(y - dy) * rim.w + x - dx];
                let pixel = &mut side.v[y * rim.w + x];
                *pixel = pixel.max(value);
            }
        }
    }
    let outline = rim.zip(&side, f32::max).grown((1.5 * fine) as usize);
    let inner = letters.grown((0.8 * fine) as usize);
    let edge = letters.zip(&letters.shrunk(2 * FINE), |a, b| (a - b).max(0.0)).blurred(fine);

    let inked = |y: &usize| letters.v[y * letters.w..(y + 1) * letters.w].iter().any(|&v| v > 0.01);
    let first = (0..letters.h).find(inked).unwrap_or(0);
    let last = (0..letters.h).rev().find(inked).unwrap_or(0);
    let down = |y: usize, height: usize| ((y as f32 - first as f32) / height.max(1) as f32).clamp(0.0, 1.0);

    let mut out = Rgba::new(letters.w, letters.h);
    for y in 0..letters.h {
        let t = down(y, last - first);
        let grey = 0.75 - 0.45 * down(y, last - first + depth);
        let silver = 0.98 - 0.25 * t;
        let shine = (1.0 - t * 2.2).clamp(0.0, 1.0) * 0.35;
        for x in 0..letters.w {
            let i = y * letters.w + x;
            if outline.v[i] <= 0.0 {
                continue;
            }
            let pixel = &mut out.p[i];
            over(pixel, OUTLINE, outline.v[i]);
            over(pixel, [grey, grey * 1.02, (grey * 1.08).min(1.0)], side.v[i] * (1.0 - rim.v[i]));
            over(pixel, [silver, silver, (silver * 1.03).min(1.0)], rim.v[i]);
            over(pixel, INNER_LINE, inner.v[i]);
            let dark = 1.0 - 0.35 * edge.v[i];
            let green = (0.05 + 0.95 * t.powf(1.3)).clamp(0.0, 1.0) * 0.85;
            let face = [0.95 + shine, green + shine, 0.05 + 0.1 * t + shine].map(|v| (v * dark).clamp(0.0, 1.0));
            over(pixel, face, letters.v[i]);
        }
    }
    out
}

/// Lays the large letters over the picture at its own size. Returns how much of each pixel the
/// letters' faces cover.
fn lay_reduced(picture: &mut Rgba, painted: &Rgba, letters: &Plane) -> Plane {
    let mut faces = Plane::new(picture.w, picture.h);
    let share = 1.0 / (FINE * FINE) as f32;
    for y in 0..picture.h {
        for x in 0..picture.w {
            let mut sum = [0.0; 4];
            let mut face = 0.0;
            for j in 0..FINE {
                for i in (y * FINE + j) * letters.w + x * FINE..(y * FINE + j) * letters.w + (x + 1) * FINE {
                    for c in 0..4 {
                        sum[c] += painted.p[i][c] * share;
                    }
                    face += letters.v[i] * share;
                }
            }
            let pixel = &mut picture.p[y * picture.w + x];
            *pixel = std::array::from_fn(|c| sum[c] + pixel[c] * (1.0 - sum[3]));
            faces.set(x, y, face);
        }
    }
    faces
}

/// A picture that lies over the logo at `offset`, moved as the logo was. `more` adds to it, by
/// the place on the logo.
fn moved_plane(old: &Plane, place: Placement, offset: [f32; 2], more: impl Fn([f32; 2]) -> f32) -> Plane {
    let mut new = Plane::new(old.w, old.h);
    for y in 0..old.h {
        for x in 0..old.w {
            let at = [x as f32 + 0.5 - offset[0], y as f32 + 0.5 - offset[1]];
            let from = place.original(at);
            new.set(x, y, old.sample(from[0] + offset[0], from[1] + offset[1]).max(more(at)));
        }
    }
    new
}

/// Moves the places sparkles come from and the trademark sign. A pane's place counts from the
/// middle of the logo, upwards.
fn move_panes(layout: &mut [u8], place: Placement) {
    let moved = |[x, y]: [f32; 2]| {
        let (w, h) = (WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
        let [x, y] = place.moved([x + w, h - y]);
        [x - w, h - y]
    };
    let panes = layout_panes(layout);
    let find = |name: &str| panes.iter().find(|(pane, _)| pane == name).map(|&(_, at)| at);
    for (_, at) in panes.iter().filter(|(name, _)| name.starts_with("EffPosition")) {
        let to = moved(pane_place(layout, *at));
        set_pane_place(layout, *at, to);
    }
    if let (Some(logo), Some(sign), Some(holder)) = (find("PicLogo"), find("PicTM"), find("TM")) {
        let [logo, sign, holder_at] = [logo, sign, holder].map(|at| pane_place(layout, at));
        let from = std::array::from_fn(|i| sign[i] + holder_at[i] - logo[i]);
        let to = moved(from);
        set_pane_place(layout, holder, std::array::from_fn(|i| holder_at[i] + to[i] - from[i]));
    }
}
