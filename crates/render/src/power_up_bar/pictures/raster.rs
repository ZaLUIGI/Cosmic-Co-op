//! The picture itself: the model turned to a three-quarter view, its triangles filled with a depth
//! buffer at three times the size, then averaged down.

use super::mesh::Tri;
use super::shading::Shading;
use super::tev::{self, Context, Fragment};
use super::{Scene, Tint, norm, recolor};
use sb4_j3d::math::{self, Mtx};

const SUPERSAMPLE: usize = 3;
/// Turned 25 degrees and tilted 15, looking from a little above.
const YAW: f32 = 0.44;
const PITCH: f32 = 0.26;
/// How much of the picture the model fills.
const FILL: f32 = 0.9;
const FAR: f32 = -1e30;

pub fn draw(scene: &mut Scene, tint: Tint, size: usize) -> Option<egui::ColorImage> {
    let (lo, hi) = turn_to_view(&mut scene.tris);
    let extent = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    if !extent.is_finite() {
        return None;
    }
    let side = size * SUPERSAMPLE;
    let mut canvas = Canvas {
        side,
        scale: if extent > 0.0 { side as f32 * FILL / extent } else { 1.0 },
        centre: [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5],
        color: vec![[0.0; 4]; side * side],
        depth: vec![FAR; side * side],
    };
    let cx = Context { textures: &scene.textures, tint, light: norm([-0.45, 0.65, 0.6]), side };
    // See-through materials go over the solid ones.
    for pass in [false, true] {
        for t in &scene.tris {
            if let Some(m) = t.material.and_then(|i| scene.shadings.get(i)).filter(|m| m.blend == pass) {
                canvas.fill(&cx, m, t);
            }
        }
    }
    Some(canvas.resolve(size, tint))
}

fn view_matrix() -> Mtx {
    let (sy, cy) = YAW.sin_cos();
    let (sp, cp) = PITCH.sin_cos();
    let yaw = [[cy, 0.0, sy, 0.0], [0.0, 1.0, 0.0, 0.0], [-sy, 0.0, cy, 0.0]];
    let pitch = [[1.0, 0.0, 0.0, 0.0], [0.0, cp, -sp, 0.0], [0.0, sp, cp, 0.0]];
    math::mul(&pitch, &yaw)
}

/// Moves every vertex into view space; returns the least and greatest corners of the result.
fn turn_to_view(tris: &mut [Tri]) -> ([f32; 3], [f32; 3]) {
    let view = view_matrix();
    let turn = math::rotation_only(&view);
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for v in tris.iter_mut().flat_map(|t| t.v.iter_mut()) {
        v.p = math::transform(&view, v.p);
        v.n = norm(math::transform(&turn, v.n));
        for k in 0..3 {
            lo[k] = lo[k].min(v.p[k]);
            hi[k] = hi[k].max(v.p[k]);
        }
    }
    (lo, hi)
}

struct Canvas {
    side: usize,
    scale: f32,
    centre: [f32; 2],
    /// Premultiplied colour of every sample.
    color: Vec<[f32; 4]>,
    depth: Vec<f32>,
}

/// The sample rows or columns a triangle can touch, clipped to the picture.
fn span(a: f32, b: f32, c: f32, side: usize) -> std::ops::RangeInclusive<isize> {
    let lo = a.min(b).min(c).floor().max(0.0) as isize;
    let hi = a.max(b).max(c).ceil().min((side - 1) as f32) as isize;
    lo..=hi
}

impl Canvas {
    fn fill(&mut self, cx: &Context, m: &Shading, t: &Tri) {
        let half = self.side as f32 * 0.5;
        let s = t.v.map(|v| [half + (v.p[0] - self.centre[0]) * self.scale, half - (v.p[1] - self.centre[1]) * self.scale]);
        let area = (s[1][0] - s[0][0]) * (s[2][1] - s[0][1]) - (s[2][0] - s[0][0]) * (s[1][1] - s[0][1]);
        if !area.is_finite() || area.abs() < 1e-6 {
            return;
        }
        for y in span(s[0][1], s[1][1], s[2][1], self.side) {
            for x in span(s[0][0], s[1][0], s[2][0], self.side) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((s[1][0] - px) * (s[2][1] - py) - (s[2][0] - px) * (s[1][1] - py)) / area;
                let w1 = ((s[2][0] - px) * (s[0][1] - py) - (s[0][0] - px) * (s[2][1] - py)) / area;
                let w = [w0, w1, 1.0 - w0 - w1];
                if w.iter().any(|&k| k < 0.0) {
                    continue;
                }
                self.pixel(cx, m, t, w, x as usize, y as usize);
            }
        }
    }

    fn pixel(&mut self, cx: &Context, m: &Shading, t: &Tri, w: [f32; 3], x: usize, y: usize) {
        let at = y * self.side + x;
        let z = w[0] * t.v[0].p[2] + w[1] * t.v[1].p[2] + w[2] * t.v[2].p[2];
        if z <= self.depth[at] {
            return;
        }
        let normal = norm([0, 1, 2].map(|k| w[0] * t.v[0].n[k] + w[1] * t.v[1].n[k] + w[2] * t.v[2].n[k]));
        let Some(c) = tev::shade(cx, m, &Fragment { tri: t, w, normal, x, y }) else { return };
        let d = &mut self.color[at];
        if m.blend {
            let a = c[3];
            *d = [0, 1, 2, 3].map(|k| {
                let src = if k < 3 { c[k] * a } else { a };
                src + d[k] * (1.0 - a)
            });
        } else {
            *d = [c[0], c[1], c[2], 1.0];
        }
        if m.z_write || !m.blend {
            self.depth[at] = z;
        }
    }

    /// Averages the samples of each pixel down to the picture's size.
    fn resolve(&self, size: usize, tint: Tint) -> egui::ColorImage {
        let n = (SUPERSAMPLE * SUPERSAMPLE) as f32;
        let mut bytes = Vec::with_capacity(size * size * 4);
        for y in 0..size {
            for x in 0..size {
                let mut sum = [0.0f32; 4];
                for j in 0..SUPERSAMPLE {
                    for i in 0..SUPERSAMPLE {
                        let c = self.color[(y * SUPERSAMPLE + j) * self.side + x * SUPERSAMPLE + i];
                        (0..4).for_each(|k| sum[k] += c[k]);
                    }
                }
                let a = sum[3];
                let mut px = [0u8; 4];
                if a > 0.0 {
                    px = [(sum[0] / a).min(1.0), (sum[1] / a).min(1.0), (sum[2] / a).min(1.0), (a / n).min(1.0)].map(|v| (v * 255.0) as u8);
                    if tint == Tint::Icy {
                        px = recolor::icy(px);
                    }
                }
                bytes.extend_from_slice(&px);
            }
        }
        crate::power_up_bar::image([size, size], &bytes)
    }
}
