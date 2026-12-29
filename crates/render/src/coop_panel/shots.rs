//! Test-only: draws a page's triangles into a picture on the CPU and writes it as a PNG, to look at what a screen comes out as.

use std::collections::HashMap;
use std::io::BufWriter;
use std::path::Path;

use egui::epaint::{ClippedPrimitive, ImageData, Primitive};
use egui::{ColorImage, TextureId, TexturesDelta};

/// The pictures egui made, kept to draw pages with.
#[derive(Default)]
pub struct Rasteriser {
    textures: HashMap<TextureId, ColorImage>,
}

/// A finished picture of opaque pixels.
pub struct Picture {
    size: [usize; 2],
    pixels: Vec<[f32; 4]>,
}

impl Rasteriser {
    /// Keeps the pictures `textures` sets, and lets go of those it frees.
    pub fn take(&mut self, textures: &TexturesDelta) {
        for (id, delta) in &textures.set {
            let image = match &delta.image {
                ImageData::Color(image) => (**image).clone(),
                ImageData::Font(font) => ColorImage { size: font.size, pixels: font.srgba_pixels(None).collect() },
            };
            match delta.pos {
                None => {
                    self.textures.insert(*id, image);
                }
                Some([x, y]) => {
                    let Some(whole) = self.textures.get_mut(id) else { continue };
                    for row in 0..image.size[1] {
                        let (from, to) = (row * image.size[0], ((y + row) * whole.size[0]) + x);
                        whole.pixels[to..to + image.size[0]].copy_from_slice(&image.pixels[from..from + image.size[0]]);
                    }
                }
            }
        }
        for id in &textures.free {
            self.textures.remove(id);
        }
    }

    /// A picture of `size` pixels, `scale` pixels to a point, of `primitives` over the `background`.
    pub fn draw(&self, primitives: &[ClippedPrimitive], size: [usize; 2], scale: f32, background: [f32; 3]) -> Picture {
        let mut picture = Picture { size, pixels: vec![[background[0], background[1], background[2], 1.0]; size[0] * size[1]] };
        for primitive in primitives {
            let Primitive::Mesh(mesh) = &primitive.primitive else { continue };
            let Some(texture) = self.textures.get(&mesh.texture_id) else { continue };
            let clip = primitive.clip_rect;
            let clip = [clip.left() * scale, clip.top() * scale, clip.right() * scale, clip.bottom() * scale];
            for triangle in mesh.indices.chunks_exact(3) {
                let [a, b, c] = [0, 1, 2].map(|i| &mesh.vertices[triangle[i] as usize]);
                picture.triangle([a, b, c].map(|v| (v.pos.x * scale, v.pos.y * scale, v.uv, v.color.to_array())), texture, clip);
            }
        }
        picture
    }
}

impl Picture {
    fn triangle(&mut self, v: [(f32, f32, egui::Pos2, [u8; 4]); 3], texture: &ColorImage, clip: [f32; 4]) {
        let area = (v[1].0 - v[0].0) * (v[2].1 - v[0].1) - (v[2].0 - v[0].0) * (v[1].1 - v[0].1);
        if area.abs() < 1e-6 {
            return;
        }
        let low = |axis: usize, bound: f32| {
            v.iter().map(|p| if axis == 0 { p.0 } else { p.1 }).fold(f32::MAX, f32::min).floor().max(bound).max(0.0) as usize
        };
        let high = |axis: usize, bound: f32, most: usize| {
            (v.iter().map(|p| if axis == 0 { p.0 } else { p.1 }).fold(f32::MIN, f32::max).ceil().min(bound).max(0.0) as usize).min(most)
        };
        let (left, right, top, bottom) = (low(0, clip[0]), high(0, clip[2], self.size[0]), low(1, clip[1]), high(1, clip[3], self.size[1]));
        for y in top..bottom {
            for x in left..right {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((v[1].0 - px) * (v[2].1 - py) - (v[2].0 - px) * (v[1].1 - py)) / area;
                let w1 = ((v[2].0 - px) * (v[0].1 - py) - (v[0].0 - px) * (v[2].1 - py)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let uv = [0, 1].map(|axis| {
                    let at = |p: &(f32, f32, egui::Pos2, [u8; 4])| if axis == 0 { p.2.x } else { p.2.y };
                    w0 * at(&v[0]) + w1 * at(&v[1]) + w2 * at(&v[2])
                });
                let tint: [f32; 4] =
                    std::array::from_fn(|c| (w0 * f32::from(v[0].3[c]) + w1 * f32::from(v[1].3[c]) + w2 * f32::from(v[2].3[c])) / 255.0);
                let tex = sample(texture, uv[0], uv[1]);
                let source: [f32; 4] = std::array::from_fn(|c| tex[c] * tint[c]);
                let dst = &mut self.pixels[y * self.size[0] + x];
                for c in 0..3 {
                    dst[c] = source[c] + dst[c] * (1.0 - source[3]);
                }
            }
        }
    }

    /// Writes the picture as a PNG.
    pub fn save(&self, path: &Path) {
        let file = BufWriter::new(std::fs::File::create(path).expect("the picture's file"));
        let mut encoder = png::Encoder::new(file, self.size[0] as u32, self.size[1] as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("the picture's header");
        let bytes: Vec<u8> = self.pixels.iter().flat_map(|p| [p[0], p[1], p[2]].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)).collect();
        writer.write_image_data(&bytes).expect("the picture's pixels");
    }
}

/// A texture's colour at a place, from 0 to 1 across and down, premultiplied.
fn sample(image: &ColorImage, u: f32, v: f32) -> [f32; 4] {
    let [w, h] = image.size;
    let (x, y) = ((u * w as f32 - 0.5).clamp(0.0, w as f32 - 1.0), (v * h as f32 - 0.5).clamp(0.0, h as f32 - 1.0));
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: usize, y: usize| image.pixels[y * w + x].to_array().map(|c| f32::from(c) / 255.0);
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
}
