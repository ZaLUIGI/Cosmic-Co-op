//! One pixel through a material's TEV stages. The stages are run as the hardware does, with the
//! lighting of a colour channel as the rasterised colour.

use super::mesh::Tri;
use super::recolor::from_hsv;
use super::shading::{Rgba, Shading, Stage};
use super::texture::Tex;
use super::{Tint, dot, norm};

pub struct Context<'a> {
    pub textures: &'a [Tex],
    pub tint: Tint,
    pub light: [f32; 3],
    /// Width of the picture being drawn, in samples.
    pub side: usize,
}

pub struct Fragment<'a> {
    pub tri: &'a Tri,
    /// Barycentric weights of the triangle's corners.
    pub w: [f32; 3],
    pub normal: [f32; 3],
    pub x: usize,
    pub y: usize,
}

const CHROME_SHINE: &str = "Env4";
const IDENTITY_MATRIX: u8 = 60;
const FIRST_TEX_MATRIX: u8 = 30;

/// The colour of the pixel, or `None` when the alpha test drops it.
pub fn shade(cx: &Context, m: &Shading, f: &Fragment) -> Option<Rgba> {
    let diffuse = dot(f.normal, cx.light).max(0.0);
    if m.mirror {
        return Some(chrome(cx, m, f.normal, diffuse));
    }
    let ras = raster_color(m, f, diffuse);
    let mut regs = [m.regs[3], m.regs[0], m.regs[1], m.regs[2]];
    apply_tint(cx, f, &mut regs);
    let out = if m.stages.is_empty() { ras } else { run_stages(cx, m, f, ras, &mut regs) };
    passes_alpha_test(m, out[3]).then_some(out)
}

/// The cloud of the Cloud Flower is white, and the Rainbow Star's colour is spread over the picture.
fn apply_tint(cx: &Context, f: &Fragment, regs: &mut [Rgba; 4]) {
    match cx.tint {
        Tint::Cloud => regs[2] = [1.0, 1.0, 1.0, regs[2][3]],
        Tint::Rainbow => {
            let hue = ((f.x + f.y) as f32 * 360.0 / (2.0 * cx.side as f32) * 1.5 + 300.0) % 360.0;
            let [r, g, b, _] = from_hsv(hue, 1.0, 1.0, 255);
            regs[1] = [r as f32 / 255.0 * 0.75, g as f32 / 255.0 * 0.75, b as f32 / 255.0 * 0.75, regs[1][3]];
        }
        _ => {}
    }
}

fn raster_color(m: &Shading, f: &Fragment, diffuse: f32) -> Rgba {
    let mut src = m.mat_color;
    if m.vtx_color || m.vtx_alpha {
        let c = f.tri.v.map(|v| v.c.map(|b| b as f32 / 255.0));
        let v: Rgba = [0, 1, 2, 3].map(|k| f.w[0] * c[0][k] + f.w[1] * c[1][k] + f.w[2] * c[2][k]);
        if m.vtx_color {
            src[..3].copy_from_slice(&v[..3]);
        }
        if m.vtx_alpha {
            src[3] = v[3];
        }
    }
    let ambient = m.amb_color[0].max(m.amb_color[1]).max(m.amb_color[2]).max(0.35);
    let lit = |c: f32| (c * (ambient + 0.85 * diffuse).min(1.0)).min(1.0);
    let pick = |c: f32, on: bool| if on { lit(c) } else { c };
    [pick(src[0], m.lit), pick(src[1], m.lit), pick(src[2], m.lit), pick(src[3], m.lit_alpha)]
}

/// The texture a map number selects, when it has pixels.
fn map_texture<'a>(cx: &Context<'a>, m: &Shading, map: u8) -> Option<&'a Tex> {
    let index = m.maps.get(map as usize).copied().flatten()?;
    cx.textures.get(index).filter(|t| !t.px.is_empty())
}

/// Grey metal, lit, with the material's shine texture laid over it as a sphere map.
fn chrome(cx: &Context, m: &Shading, n: [f32; 3], diffuse: f32) -> Rgba {
    let half = norm([cx.light[0], cx.light[1], cx.light[2] + 1.0]);
    let mut v = 0.22 + 0.5 * diffuse + 0.6 * dot(n, half).max(0.0).powf(24.0);
    for st in &m.stages {
        if let Some(tex) = map_texture(cx, m, st.map).filter(|t| t.name == CHROME_SHINE) {
            v += 0.5 * tex.sample(n[0] * 0.5 + 0.5, -n[1] * 0.5 + 0.5)[3] as f32 / 255.0;
        }
    }
    let v = v.min(1.0);
    [v * 0.95, v * 0.97, v, 1.0]
}

fn tex_coords(m: &Shading, f: &Fragment, coord: usize) -> (f32, f32) {
    let (source, matrix) = m.gens.get(coord).map_or((4, IDENTITY_MATRIX), |g| (g.source, g.matrix));
    match source {
        1 => (f.normal[0] * 0.5 + 0.5, -f.normal[1] * 0.5 + 0.5),
        4..=6 => {
            let k = (source - 4) as usize;
            let v = &f.tri.v;
            let mut u = f.w[0] * v[0].u[k] + f.w[1] * v[1].u[k] + f.w[2] * v[2].u[k];
            let mut t = f.w[0] * v[0].v[k] + f.w[1] * v[1].v[k] + f.w[2] * v[2].v[k];
            if (FIRST_TEX_MATRIX..IDENTITY_MATRIX).contains(&matrix) && (matrix - FIRST_TEX_MATRIX) % 3 == 0 {
                if let Some(tm) = m.tex_matrices.get(((matrix - FIRST_TEX_MATRIX) / 3) as usize).copied().flatten() {
                    u = (u - tm.center[0]) * tm.scale[0] + tm.center[0] + tm.translation[0];
                    t = (t - tm.center[1]) * tm.scale[1] + tm.center[1] + tm.translation[1];
                }
            }
            (u, t)
        }
        _ => (0.0, 0.0),
    }
}

fn swizzle(c: Rgba, sel: [u8; 4]) -> Rgba {
    sel.map(|s| c[(s & 3) as usize])
}

/// The konst colour a stage selects, with its alpha.
fn konst(m: &Shading, st: &Stage) -> Rgba {
    let fraction = |s: u8| (8 - s as i32) as f32 / 8.0;
    let channel = |s: u8| {
        let k = m.konst[((s - (s & !3)) & 3) as usize];
        match s & !3 {
            0x10 => k[0],
            0x14 => k[1],
            0x18 => k[2],
            _ => k[3],
        }
    };
    let rgb = match st.konst_color {
        s if s < 8 => [fraction(s); 3],
        s if (0x0C..0x10).contains(&s) => {
            let k = m.konst[(s - 0x0C) as usize];
            [k[0], k[1], k[2]]
        }
        s if s >= 0x10 => [channel(s); 3],
        _ => [0.0; 3],
    };
    let alpha = match st.konst_alpha {
        s if s < 8 => fraction(s),
        s if s >= 0x10 => channel(s),
        _ => 1.0,
    };
    [rgb[0], rgb[1], rgb[2], alpha]
}

struct Inputs<'a> {
    regs: &'a [Rgba; 4],
    tex: Rgba,
    ras: Rgba,
    konst: Rgba,
}

impl Inputs<'_> {
    fn color(&self, i: u8, ch: usize) -> f32 {
        match i {
            0..=7 => self.regs[(i / 2) as usize][if i % 2 == 0 { ch } else { 3 }],
            8 => self.tex[ch],
            9 => self.tex[3],
            10 => self.ras[ch],
            11 => self.ras[3],
            12 => 1.0,
            13 => 0.5,
            14 => self.konst[ch],
            _ => 0.0,
        }
    }

    fn alpha(&self, i: u8) -> f32 {
        match i {
            0..=3 => self.regs[i as usize][3],
            4 => self.tex[3],
            5 => self.ras[3],
            6 => self.konst[3],
            _ => 0.0,
        }
    }
}

/// One TEV formula: (d +/- lerp(a, b, c)) with bias, scale and clamp. `f` is the stage's formula bytes.
fn combine(a: f32, b: f32, c: f32, d: f32, f: &[u8; 9]) -> f32 {
    let c = c.clamp(0.0, 1.0);
    let lerp = (1.0 - c) * a + c * b;
    let bias = match f[5] {
        1 => 0.5,
        2 => -0.5,
        _ => 0.0,
    };
    let scale = match f[6] {
        1 => 2.0,
        2 => 4.0,
        3 => 0.5,
        _ => 1.0,
    };
    let v = (if f[4] == 1 { d - lerp } else { d + lerp } + bias) * scale;
    if f[7] != 0 { v.clamp(0.0, 1.0) } else { v.clamp(-4.0, 4.0) }
}

fn run_stages(cx: &Context, m: &Shading, f: &Fragment, ras: Rgba, regs: &mut [Rgba; 4]) -> Rgba {
    let mut last = 0;
    for st in &m.stages {
        let tex = match map_texture(cx, m, st.map).filter(|_| st.coord < 8) {
            Some(t) => {
                let (u, v) = tex_coords(m, f, st.coord as usize);
                t.sample(u, v).map(|b| b as f32 / 255.0)
            }
            None => [1.0; 4],
        };
        let inputs = Inputs {
            regs,
            tex: swizzle(tex, m.swap[st.tex_swap]),
            ras: if st.channel == 0xFF { [0.0; 4] } else { swizzle(ras, m.swap[st.ras_swap]) },
            konst: konst(m, st),
        };
        let c = &st.color;
        let rgb = [0, 1, 2].map(|ch| combine(inputs.color(c[0], ch), inputs.color(c[1], ch), inputs.color(c[2], ch), inputs.color(c[3], ch), c));
        let a = &st.alpha;
        let alpha = combine(inputs.alpha(a[0]), inputs.alpha(a[1]), inputs.alpha(a[2]), inputs.alpha(a[3]), a);
        let (color_reg, alpha_reg) = ((c[8] & 3) as usize, (a[8] & 3) as usize);
        regs[color_reg][..3].copy_from_slice(&rgb);
        regs[alpha_reg][3] = alpha;
        last = color_reg;
    }
    [regs[last][0], regs[last][1], regs[last][2], regs[0][3]].map(|v| v.clamp(0.0, 1.0))
}

fn passes_alpha_test(m: &Shading, alpha: f32) -> bool {
    let test = |compare: u8, reference: u8| {
        let r = reference as f32 / 255.0;
        match compare {
            0 => false,
            1 => alpha < r,
            2 => (alpha - r).abs() < 0.002,
            3 => alpha <= r,
            4 => alpha > r,
            5 => (alpha - r).abs() >= 0.002,
            6 => alpha >= r,
            _ => true,
        }
    };
    let t = &m.alpha_test;
    let (a, b) = (test(t.compare[0], t.reference[0]), test(t.compare[1], t.reference[1]));
    match t.op {
        0 => a && b,
        1 => a || b,
        2 => a != b,
        _ => a == b,
    }
}
