//! Side-by-side comparison pictures and PNG output.

use crate::upscale::Rgba;
use std::path::Path;

pub fn write_png(path: &Path, img: &Rgba) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&img.pixels).map_err(|e| e.to_string())
}

/// A window of at most `max` by `max` texels with the most detail (largest sum of differences
/// between neighbours), stepping by a quarter of `max`.
pub fn busiest_window(img: &Rgba, max: u32) -> (u32, u32, u32, u32) {
    let (w, h) = (img.width.min(max), img.height.min(max));
    if w == img.width && h == img.height {
        return (0, 0, w, h);
    }
    let detail = |x: u32, y: u32| -> u64 {
        let p = |x: u32, y: u32| &img.pixels[((y * img.width + x) * 4) as usize..][..4];
        let (a, r, d) = (p(x, y), p((x + 1).min(img.width - 1), y), p(x, (y + 1).min(img.height - 1)));
        (0..4).map(|c| (a[c].abs_diff(r[c]) as u64 + a[c].abs_diff(d[c]) as u64) * if c == 3 { 2 } else { 1 }).sum()
    };
    let step = (max / 4).max(1);
    let mut best = (0, 0, 0u64);
    let mut y0 = 0;
    loop {
        let mut x0 = 0;
        loop {
            let mut sum = 0u64;
            for y in (y0..y0 + h).step_by(2) {
                for x in (x0..x0 + w).step_by(2) {
                    sum += detail(x, y);
                }
            }
            if sum > best.2 {
                best = (x0, y0, sum);
            }
            if x0 + w >= img.width {
                break;
            }
            x0 = (x0 + step).min(img.width - w);
        }
        if y0 + h >= img.height {
            break;
        }
        y0 = (y0 + step).min(img.height - h);
    }
    (best.0, best.1, w, h)
}

pub fn crop(img: &Rgba, x0: u32, y0: u32, w: u32, h: u32) -> Rgba {
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in y0..y0 + h {
        let start = ((y * img.width + x0) * 4) as usize;
        pixels.extend_from_slice(&img.pixels[start..start + (w * 4) as usize]);
    }
    Rgba { width: w, height: h, pixels }
}

/// Lays pictures out in rows on a dark background; transparent parts show a checkerboard.
pub struct Sheet {
    rows: Vec<Vec<Rgba>>,
}

const GAP: u32 = 12;

impl Sheet {
    pub fn new() -> Sheet {
        Sheet { rows: Vec::new() }
    }

    pub fn push_row(&mut self, row: Vec<Rgba>) {
        self.rows.push(row);
    }

    pub fn render(&self) -> Rgba {
        let width = self.rows.iter().map(|r| r.iter().map(|i| i.width + GAP).sum::<u32>() + GAP).max().unwrap_or(GAP);
        let height = self.rows.iter().map(|r| r.iter().map(|i| i.height).max().unwrap_or(0) + GAP).sum::<u32>() + GAP;
        let mut out = Rgba { width, height, pixels: [18u8, 18, 22, 255].repeat((width * height) as usize) };
        let mut y = GAP;
        for row in &self.rows {
            let mut x = GAP;
            for img in row {
                for py in 0..img.height {
                    for px in 0..img.width {
                        let s = ((py * img.width + px) * 4) as usize;
                        let checker = if ((px / 16) + (py / 16)) % 2 == 0 { 64.0 } else { 96.0 };
                        let a = img.pixels[s + 3] as f32 / 255.0;
                        let d = (((y + py) * width + x + px) * 4) as usize;
                        for c in 0..3 {
                            out.pixels[d + c] = (img.pixels[s + c] as f32 * a + checker * (1.0 - a)).round() as u8;
                        }
                    }
                }
                x += img.width + GAP;
            }
            y += row.iter().map(|i| i.height).max().unwrap_or(0) + GAP;
        }
        out
    }
}
