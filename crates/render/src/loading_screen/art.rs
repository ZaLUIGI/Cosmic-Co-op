//! The loading screen's pictures and fonts: the sky and the characters from the `loading` folder,
//! the logo and the faces from the player's game. What is missing is left out.

use std::path::{Path, PathBuf};

use egui::{Color32, ColorImage, FontData, FontDefinitions, FontFamily, TextureHandle, TextureId, TextureOptions, Vec2, vec2};

use sb4_settings::Character;

use super::crew::POSED;
use crate::faces::{Faces, Painted};

pub const BOLD: &str = "loading bold";
pub const BODY: &str = "loading body";

const BOLD_FONTS: [&str; 8] = [
    "C:/Windows/Fonts/segoeuib.ttf",
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
    "/Library/Fonts/Arial Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
    "/system/fonts/Roboto-Regular.ttf",
];

const GLOW_SIZE: usize = 128;

/// The room around a character's outline, in its pixels: each is four of the picture's.
pub const HALO_ROOM: usize = 12;
pub const HALO_PIXEL: usize = 4;
const HALO_BLUR: i32 = 3;

/// Everything as it was read, to be handed to the graphics card.
pub struct Files {
    nebula: Option<ColorImage>,
    far_stars: Option<ColorImage>,
    near_stars: Option<ColorImage>,
    logo: Option<ColorImage>,
    faces: Painted,
    crew: Vec<(Character, ColorImage, ColorImage)>,
    fonts: FontDefinitions,
}

impl Files {
    /// `game` is the game's `files` folder.
    pub fn read(game: &Path, pictures: &Path) -> Files {
        let png = |name: &str| read_png(&pictures.join(name));
        let sky = |name: &str| {
            png(name).map(|mut image| {
                image.pixels.iter_mut().for_each(|pixel| *pixel = light(*pixel));
                image
            })
        };
        let logo = sb4_cosmic_ui::logo::picture(game).map_err(|e| eprintln!("[look] no logo for the loading screen: {e}")).ok();
        Files {
            nebula: sky("nebula.png"),
            far_stars: sky("stars_far.png"),
            near_stars: sky("stars_near.png"),
            logo: logo.map(|logo| {
                let pixels = logo.p.iter().map(|pixel| {
                    let [r, g, b, a] = pixel.map(|v| (v * 255.0).round() as u8);
                    Color32::from_rgba_premultiplied(r, g, b, a)
                });
                ColorImage { size: [logo.w, logo.h], pixels: pixels.collect() }
            }),
            faces: Painted::read(game),
            crew: POSED.iter().filter_map(|&(who, name)| png(name).map(|image| (who, halo(&image), image))).collect(),
            fonts: fonts(),
        }
    }
}

/// A picture on the graphics card, and its size in pixels.
pub struct Texture {
    handle: TextureHandle,
    pub size: Vec2,
}

impl Texture {
    fn new(ctx: &egui::Context, name: &str, image: ColorImage) -> Texture {
        let size = vec2(image.size[0] as f32, image.size[1] as f32);
        Texture { handle: ctx.load_texture(format!("loading {name}"), image, TextureOptions::LINEAR), size }
    }

    pub fn id(&self) -> TextureId {
        self.handle.id()
    }
}

pub struct Figure {
    pub who: Character,
    pub picture: Texture,
    /// Its outline, soft and white.
    pub halo: Texture,
}

pub struct Art {
    /// A soft round light.
    pub glow: Texture,
    pub nebula: Option<Texture>,
    pub far_stars: Option<Texture>,
    pub near_stars: Option<Texture>,
    pub logo: Option<Texture>,
    pub faces: Faces,
    pub crew: Vec<Figure>,
}

impl Art {
    pub fn new(ctx: &egui::Context, files: Files) -> Art {
        ctx.set_fonts(files.fonts);
        let load = |name: &str, image: Option<ColorImage>| image.map(|image| Texture::new(ctx, name, image));
        Art {
            glow: Texture::new(ctx, "glow", glow()),
            nebula: load("nebula", files.nebula),
            far_stars: load("far stars", files.far_stars),
            near_stars: load("near stars", files.near_stars),
            logo: load("logo", files.logo),
            faces: Faces::new(ctx, files.faces),
            crew: files
                .crew
                .into_iter()
                .map(|(who, halo, picture)| Figure { who, picture: Texture::new(ctx, "character", picture), halo: Texture::new(ctx, "halo", halo) })
                .collect(),
        }
    }
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let rest = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (name, files) in [(BOLD, BOLD_FONTS), (BODY, crate::name_tags::FONTS)] {
        let mut family = rest.clone();
        if let Some(font) = files.iter().find_map(|path| std::fs::read(path).ok()) {
            fonts.font_data.insert(name.into(), FontData::from_owned(font));
            family.insert(0, name.into());
        }
        fonts.families.insert(FontFamily::Name(name.into()), family);
    }
    fonts
}

fn read_png(path: &PathBuf) -> Option<ColorImage> {
    let mut decoder = png::Decoder::new(std::fs::File::open(path).ok()?);
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut bytes = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut bytes).ok()?;
    (info.color_type == png::ColorType::Rgba).then(|| straight([info.width as usize, info.height as usize], &bytes[..info.buffer_size()]))
}

/// A picture whose colours are not yet multiplied by its alpha.
fn straight(size: [usize; 2], rgba: &[u8]) -> ColorImage {
    let pixels = rgba.chunks_exact(4).map(|p| {
        let [r, g, b] = [p[0], p[1], p[2]].map(|v| (u32::from(v) * u32::from(p[3]) / 255) as u8);
        Color32::from_rgba_premultiplied(r, g, b, p[3])
    });
    ColorImage { size, pixels: pixels.collect() }
}

/// Its black becomes see-through.
fn light(pixel: Color32) -> Color32 {
    let [r, g, b, _] = pixel.to_array();
    Color32::from_rgba_premultiplied(r, g, b, r.max(g).max(b))
}

fn white(alpha: f32) -> Color32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
    Color32::from_rgba_premultiplied(a, a, a, a)
}

fn glow() -> ColorImage {
    let from_middle = |i: usize| (i as f32 + 0.5) / GLOW_SIZE as f32 * 2.0 - 1.0;
    let mut image = ColorImage::new([GLOW_SIZE; 2], Color32::TRANSPARENT);
    for y in 0..GLOW_SIZE {
        for x in 0..GLOW_SIZE {
            let far = from_middle(x).hypot(from_middle(y)).min(1.0);
            image[(x, y)] = white((1.0 - far).powi(3));
        }
    }
    image
}

/// The shape of a picture, smaller and blurred, with room around it.
fn halo(picture: &ColorImage) -> ColorImage {
    let [w, h] = picture.size.map(|side| side.div_ceil(HALO_PIXEL) + 2 * HALO_ROOM);
    let mut shape = vec![0.0; w * h];
    for y in 0..picture.size[1] {
        for x in 0..picture.size[0] {
            let at = (y / HALO_PIXEL + HALO_ROOM) * w + x / HALO_PIXEL + HALO_ROOM;
            shape[at] += f32::from(picture[(x, y)].a()) / (255.0 * (HALO_PIXEL * HALO_PIXEL) as f32);
        }
    }
    let share = 1.0 / (2 * HALO_BLUR + 1) as f32;
    // Three box blurs come close to a Gaussian one.
    for _ in 0..3 {
        for [dx, dy] in [[1, 0], [0, 1]] {
            let from = shape.clone();
            for (i, value) in shape.iter_mut().enumerate() {
                let (x, y) = ((i % w) as i32, (i / w) as i32);
                let near = |k: i32| from[(y + k * dy).clamp(0, h as i32 - 1) as usize * w + (x + k * dx).clamp(0, w as i32 - 1) as usize];
                *value = (-HALO_BLUR..=HALO_BLUR).map(near).sum::<f32>() * share;
            }
        }
    }
    ColorImage { size: [w, h], pixels: shape.into_iter().map(|value| white(value * 1.6)).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_halo_reaches_past_the_picture_and_fades_out() {
        let halo = halo(&ColorImage::new([40, 80], Color32::WHITE));
        assert_eq!(halo.size, [10 + 2 * HALO_ROOM, 20 + 2 * HALO_ROOM]);
        assert_eq!(halo[(HALO_ROOM + 5, HALO_ROOM + 10)], Color32::WHITE);
        assert!(halo[(HALO_ROOM - 2, HALO_ROOM + 10)].a() > 0);
        assert_eq!(halo[(0, 0)].a(), 0);
    }
}
