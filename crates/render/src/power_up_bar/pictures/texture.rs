//! A model's textures, decoded for sampling.

use sb4_formats::gxtex;
use sb4_j3d::Model;

pub struct Tex {
    pub name: String,
    pub width: usize,
    pub height: usize,
    wrap_s: u8,
    wrap_t: u8,
    /// Empty when the texture can't be used.
    pub px: Vec<[u8; 4]>,
}

pub fn load(model: &Model) -> Vec<Tex> {
    model
        .textures
        .iter()
        .map(|t| {
            let (width, height) = (t.width as usize, t.height as usize);
            let usable = width > 0 && height > 0 && t.width as u32 <= gxtex::MAX_SIDE && t.height as u32 <= gxtex::MAX_SIDE;
            let px = if usable { decode(model, t).unwrap_or_else(|| vec![[255; 4]; width * height]) } else { Vec::new() };
            Tex { name: t.name.clone(), width, height, wrap_s: t.wrap_s, wrap_t: t.wrap_t, px }
        })
        .collect()
}

fn decode(model: &Model, t: &sb4_j3d::Texture) -> Option<Vec<[u8; 4]>> {
    let palette = match t.palette {
        Some((format, count, at)) => Some(gxtex::decode_palette(format as u32, model.bytes.get(at..)?, count as usize)?),
        None => None,
    };
    let rgba = gxtex::decode(t.format as u32, t.width as u32, t.height as u32, model.bytes.get(t.data..)?, palette.as_deref())?;
    Some(rgba.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect())
}

fn wrap(t: f32, n: usize, mode: u8) -> usize {
    let n = n as i64;
    let i = (t * n as f32).floor() as i64;
    let at = match mode {
        0 => i.clamp(0, n - 1),
        2 => {
            let p = i.rem_euclid(2 * n);
            if p < n { p } else { 2 * n - 1 - p }
        }
        _ => i.rem_euclid(n),
    };
    at as usize
}

impl Tex {
    /// The texel at (u, v); the texture must have pixels.
    pub fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        self.px[wrap(v, self.height, self.wrap_t) * self.width + wrap(u, self.width, self.wrap_s)]
    }
}
