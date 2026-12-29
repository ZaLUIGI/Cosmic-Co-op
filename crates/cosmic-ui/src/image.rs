//! The pictures the logo is put together from, and the filters that shape its letters.

/// One value per pixel, 0 to 1.
#[derive(Clone)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub v: Vec<f32>,
}

impl Plane {
    pub fn new(w: usize, h: usize) -> Plane {
        Plane { w, h, v: vec![0.0; w * h] }
    }

    pub fn set(&mut self, x: usize, y: usize, value: f32) {
        self.v[y * self.w + x] = value;
    }

    /// Nothing outside the picture.
    pub fn get(&self, x: i32, y: i32) -> f32 {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 { 0.0 } else { self.v[y as usize * self.w + x as usize] }
    }

    /// The value at a point, where pixel centres are at halves.
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        let (fx, fy) = (x - 0.5, y - 0.5);
        let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let row = |y: i32| self.get(x0, y) * (1.0 - tx) + self.get(x0 + 1, y) * tx;
        row(y0) * (1.0 - ty) + row(y0 + 1) * ty
    }

    /// Pixel by pixel from two planes of the same size.
    pub fn zip(&self, other: &Plane, f: impl Fn(f32, f32) -> f32) -> Plane {
        Plane { w: self.w, h: self.h, v: self.v.iter().zip(&other.v).map(|(&a, &b)| f(a, b)).collect() }
    }

    fn transposed(&self) -> Plane {
        let mut out = Plane::new(self.h, self.w);
        for y in 0..self.h {
            for x in 0..self.w {
                out.v[x * self.h + y] = self.v[y * self.w + x];
            }
        }
        out
    }

    /// Runs a filter along the rows, then along the columns.
    fn both_ways(&self, f: impl Fn(&[f32], usize) -> f32) -> Plane {
        let along = |plane: &Plane| {
            let mut out = Plane::new(plane.w, plane.h);
            for (row, to) in plane.v.chunks(plane.w).zip(out.v.chunks_mut(plane.w)) {
                for (x, value) in to.iter_mut().enumerate() {
                    *value = f(row, x);
                }
            }
            out
        };
        along(&along(self).transposed()).transposed()
    }

    /// The largest value within `r` pixels each way.
    pub fn grown(&self, r: usize) -> Plane {
        self.both_ways(|row, x| row[x.saturating_sub(r)..(x + r + 1).min(row.len())].iter().copied().fold(0.0, f32::max))
    }

    /// The smallest value within `r` pixels each way; outside the picture is empty.
    pub fn shrunk(&self, r: usize) -> Plane {
        self.both_ways(|row, x| {
            if x < r || x + r >= row.len() { 0.0 } else { row[x - r..=x + r].iter().copied().fold(1.0, f32::min) }
        })
    }

    pub fn blurred(&self, sigma: f32) -> Plane {
        let r = (sigma * 3.0).ceil() as i32;
        let mut kernel: Vec<f32> = (-r..=r).map(|i| (-0.5 * (i * i) as f32 / (sigma * sigma)).exp()).collect();
        let sum: f32 = kernel.iter().sum();
        kernel.iter_mut().for_each(|k| *k /= sum);
        self.both_ways(|row, x| {
            let last = row.len() as i32 - 1;
            (-r..=r).zip(&kernel).map(|(i, k)| k * row[(x as i32 + i).clamp(0, last) as usize]).sum()
        })
    }
}

/// Red, green, blue and alpha, the colours already multiplied by alpha.
#[derive(Clone)]
pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub p: Vec<[f32; 4]>,
}

impl Rgba {
    pub fn new(w: usize, h: usize) -> Rgba {
        Rgba { w, h, p: vec![[0.0; 4]; w * h] }
    }

    /// Resized with a Lanczos filter, smoothed when it shrinks.
    pub fn resized(&self, w: usize, h: usize) -> Rgba {
        self.resized_rows(w).transposed().resized_rows(h).transposed()
    }

    fn transposed(&self) -> Rgba {
        let mut out = Rgba::new(self.h, self.w);
        for y in 0..self.h {
            for x in 0..self.w {
                out.p[x * self.h + y] = self.p[y * self.w + x];
            }
        }
        out
    }

    fn resized_rows(&self, w: usize) -> Rgba {
        let mut out = Rgba::new(w, self.h);
        let scale = w as f32 / self.w as f32;
        let filter = scale.min(1.0);
        let support = 3.0 / filter;
        for x in 0..w {
            let centre = (x as f32 + 0.5) / scale - 0.5;
            let weights: Vec<(usize, f32)> = ((centre - support).floor() as i32..=(centre + support).ceil() as i32)
                .map(|s| (s.clamp(0, self.w as i32 - 1) as usize, lanczos((s as f32 - centre) * filter)))
                .collect();
            let sum: f32 = weights.iter().map(|(_, weight)| weight).sum();
            for y in 0..self.h {
                let row = &self.p[y * self.w..(y + 1) * self.w];
                let mut pixel: [f32; 4] =
                    std::array::from_fn(|c| (weights.iter().map(|&(s, weight)| row[s][c] * weight).sum::<f32>() / sum).max(0.0));
                pixel[3] = pixel[3].min(1.0);
                for c in 0..3 {
                    pixel[c] = pixel[c].min(pixel[3]);
                }
                out.p[y * w + x] = pixel;
            }
        }
        out
    }
}

fn lanczos(x: f32) -> f32 {
    let x = x.abs();
    if x < 1e-6 {
        return 1.0;
    }
    if x >= 3.0 {
        return 0.0;
    }
    let px = std::f32::consts::PI * x;
    3.0 * px.sin() * (px / 3.0).sin() / (px * px)
}

/// Lays a colour over a pixel.
pub fn over(under: &mut [f32; 4], colour: [f32; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    for c in 0..3 {
        under[c] = colour[c] * a + under[c] * (1.0 - a);
    }
    under[3] = a + under[3] * (1.0 - a);
}
