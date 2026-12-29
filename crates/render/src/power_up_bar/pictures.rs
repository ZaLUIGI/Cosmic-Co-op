//! Pictures of the power-up items, drawn from the item models on the player's own disc
//! (ObjectData/PowerUpFire.arc and so on) by a small software renderer. Nothing of the game's is shipped.

mod mesh;
mod raster;
mod read;
mod recolor;
mod shading;
mod tev;
mod texture;

use mesh::Tri;
use sb4_formats::archive::Archive;
use sb4_j3d::Model;
use shading::Shading;
use std::path::Path;
use texture::Tex;

/// How a picture is changed from the model as the disc has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    None,
    /// The Fire Flower made an Ice Flower.
    Icy,
    /// The Power Star made a Red Star.
    Red,
    /// The Rainbow Star, whose colour the game animates.
    Rainbow,
    /// The Cloud Flower, whose cloud's colour register the game sets (white).
    Cloud,
}

const MAX_SIZE: usize = 1024;

/// The picture of an item, `size` pixels square on a see-through background. `files` is the game's
/// `files` folder and `archive` the name of the item's archive in ObjectData. `None` when there is
/// no such archive or the model is one this reader can't follow.
pub fn item(files: &Path, archive: &str, size: usize, tint: Tint) -> Option<egui::ColorImage> {
    if size == 0 || size > MAX_SIZE {
        return None;
    }
    let mut scene = Scene::load(files, archive, tint)?;
    raster::draw(&mut scene, tint, size)
}

struct Scene {
    tris: Vec<Tri>,
    shadings: Vec<Shading>,
    textures: Vec<Tex>,
}

const SHINE_DUMMY: &str = "IndDummy";
const STAR_COLOURS: &str = "PowerStar.";

impl Scene {
    fn load(files: &Path, archive: &str, tint: Tint) -> Option<Scene> {
        let arc = Archive::open(std::fs::read(files.join("ObjectData").join(format!("{archive}.arc"))).ok()?)?;
        let model = Model::parse(arc.bytes(model_file(&arc, archive)?).to_vec())?;
        let mut shadings = shading::read(&model)?;
        let textures = texture::load(&model);
        mark_mirrors(&textures, &mut shadings);
        if tint == Tint::Red {
            show_reddest_star(&textures, &mut shadings);
        }
        if let Some(file) = arc.with_extension("brk").next() {
            shading::apply_register_animation(arc.bytes(file), &mut shadings);
        }
        Some(Scene { tris: mesh::triangles(&model)?, shadings, textures })
    }
}

/// The archive's model named after it, else its first model.
fn model_file<'a>(arc: &'a Archive, archive: &str) -> Option<&'a sb4_formats::archive::ArchiveFile> {
    let wanted = archive.to_ascii_lowercase();
    let mut found = None;
    for f in arc.files.iter().filter(|f| matches!(f.extension().as_str(), "bdl" | "bmd")) {
        let name = f.name().to_ascii_lowercase();
        let named = name.rsplit_once('.').is_some_and(|(stem, _)| stem == wanted);
        if found.is_none() || named {
            found = Some(f);
        }
        if named {
            break;
        }
    }
    found
}

/// A material that reads the dummy texture has the screen put behind it by the game: a chrome reflection.
fn mark_mirrors(textures: &[Tex], shadings: &mut [Shading]) {
    let Some(dummy) = textures.iter().position(|t| t.name == SHINE_DUMMY) else { return };
    for s in shadings {
        s.mirror = s.maps.contains(&Some(dummy));
    }
}

/// The Power Star's colours are its PowerStar.N textures (the game picks one per star); the Red Star
/// is drawn with the reddest of them.
fn show_reddest_star(textures: &[Tex], shadings: &mut [Shading]) {
    let redness = |t: &Tex| t.px.iter().map(|p| p[0] as f32 - 0.5 * (p[1] as f32 + p[2] as f32)).sum::<f32>() / t.px.len() as f32;
    let is_colour = |i: usize| textures[i].name.starts_with(STAR_COLOURS);
    let mut best = 0.0;
    let mut red = None;
    for (i, t) in textures.iter().enumerate().filter(|(i, t)| is_colour(*i) && !t.px.is_empty()) {
        let score = redness(t);
        if score > best {
            (best, red) = (score, Some(i));
        }
    }
    let Some(red) = red else { return };
    for map in shadings.iter_mut().flat_map(|s| s.maps.iter_mut()) {
        if map.is_some_and(is_colour) {
            *map = Some(red);
        }
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = dot(v, v).sqrt();
    if l > 1e-12 { v.map(|c| c / l) } else { [0.0, 0.0, 1.0] }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bar's items left to right: each one's archive and tint. The disc has no Ice Flower or Red
    /// Star: the Fire Flower and the Power Star are tinted.
    const ITEMS: [(&str, Tint); 10] = [
        ("MarioCap", Tint::None),
        ("PowerUpCloud", Tint::Cloud),
        ("PowerUpRock", Tint::None),
        ("PowerUpBee", Tint::None),
        ("PowerUpTeresa", Tint::None),
        ("PowerUpFire", Tint::None),
        ("PowerUpHopper", Tint::None),
        ("PowerUpInvincible", Tint::Rainbow),
        ("PowerUpFire", Tint::Icy),
        ("PowerStar", Tint::Red),
    ];

    fn write_png(path: &Path, image: &egui::ColorImage) {
        let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
        let mut encoder =
            png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path).unwrap()), image.size[0] as u32, image.size[1] as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&bytes).unwrap();
    }

    /// Draws the ten items from the game's extracted files into the folder named by PICTURES_OUT.
    #[test]
    #[ignore = "needs the extracted game files; set PICTURES_OUT to a folder"]
    fn all_items() {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extracted/files");
        let out = std::path::PathBuf::from(std::env::var_os("PICTURES_OUT").expect("PICTURES_OUT names the folder to write to"));
        std::fs::create_dir_all(&out).unwrap();
        for (n, (archive, tint)) in ITEMS.into_iter().enumerate() {
            let image = item(&files, archive, 128, tint).unwrap_or_else(|| panic!("no picture of {archive}"));
            assert!(image.pixels.iter().any(|p| p.a() > 0), "{archive} came out empty");
            write_png(&out.join(format!("{n}_{archive}_{tint:?}.png")), &image);
        }
    }
}
