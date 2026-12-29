//! A layout's materials: the console's colour stages, worked out here for every pixel of a quad
//! and kept as a picture.

use sb4_assets::be;
use sb4_formats::Image;

use super::{Colour, Corners, WHITE, colour, floats};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Map {
    pub picture: usize,
    /// Past the edges: 0 holds, 1 repeats, 2 mirrors.
    pub wrap: [u8; 2],
}

/// Half of a colour stage: for the colours, or for alpha.
#[derive(Clone, Copy, Debug)]
struct Combine {
    inputs: [u8; 4],
    subtract: bool,
    bias: f32,
    scale: f32,
    clamp: bool,
    /// The register it is written to.
    to: usize,
    constant: u8,
}

impl Combine {
    fn read(d: &[u8], at: usize) -> Option<Combine> {
        let [ab, cd, op, out]: [u8; 4] = d.get(at..at + 4)?.try_into().ok()?;
        Some(Combine {
            inputs: [ab & 15, ab >> 4, cd & 15, cd >> 4],
            subtract: op & 1 != 0,
            bias: [0.0, 0.5, -0.5, 0.0][usize::from(op >> 4 & 3)],
            scale: [1.0, 2.0, 4.0, 0.5][usize::from(op >> 6)],
            clamp: out & 1 != 0,
            to: usize::from(out >> 1 & 3),
            constant: out >> 3,
        })
    }

    fn run(&self, [a, b, c, d]: [f32; 4]) -> f32 {
        let [a, b, c] = [a, b, c].map(|v| v.clamp(0.0, 1.0));
        let mixed = a * (1.0 - c) + b * c;
        let value = (if self.subtract { d - mixed } else { d + mixed } + self.bias) * self.scale;
        if self.clamp { value.clamp(0.0, 1.0) } else { value.clamp(-4.0, 4.0) }
    }

    fn plain(&self) -> bool {
        !self.subtract && self.bias == 0.0 && self.to == 0
    }
}

#[derive(Clone, Copy, Debug)]
struct Stage {
    coordinate: u8,
    map: u8,
    swap: usize,
    colour: Combine,
    alpha: Combine,
}

impl Stage {
    fn read(d: &[u8], at: usize) -> Option<Stage> {
        Some(Stage {
            coordinate: be::u8(d, at)?,
            map: be::u8(d, at + 2)?,
            swap: usize::from(be::u8(d, at + 3)? >> 2 & 3),
            colour: Combine::read(d, at + 4)?,
            alpha: Combine::read(d, at + 8)?,
        })
    }

    /// Only multiplies by the quad's corner colours, which is left for the drawing.
    fn multiplies_corners(&self) -> bool {
        self.colour.inputs == [15, 0, 10, 15]
            && self.colour.plain()
            && self.alpha.inputs == [7, 0, 5, 7]
            && self.alpha.plain()
            && self.alpha.scale == 1.0
    }
}

#[derive(Clone, Debug)]
pub struct Material {
    pub name: String,
    /// The stages' registers; the first two are a plain material's "black" and "white".
    pub registers: [Colour; 3],
    pub constants: [Colour; 4],
    pub maps: Vec<Map>,
    /// How a picture is moved: across, up, turned, and its two scales.
    pub moves: Vec<[f32; 5]>,
    /// The matrix each picture coordinate goes through, as the console numbers them.
    coordinates: Vec<u8>,
    pub colour: Colour,
    /// The colours, and the alpha, come from the quad's corners rather than from `colour`.
    pub from_corners: [bool; 2],
    swaps: [[usize; 4]; 4],
    stages: Vec<Stage>,
    /// Its light is added to what is behind it.
    pub adds: bool,
}

/// How many of a thing follow, from a material's flags.
fn bits(flags: u32, at: u32, count: u32) -> usize {
    (flags >> at & ((1 << count) - 1)) as usize
}

impl Material {
    pub fn read_all(d: &[u8]) -> Option<Vec<Material>> {
        (0..usize::from(be::u16(d, 8)?)).map(|i| Material::read(d, be::u32(d, 12 + i * 4)? as usize)).collect()
    }

    fn read(d: &[u8], start: usize) -> Option<Material> {
        let mut registers = [WHITE; 3];
        for (i, part) in registers.iter_mut().flatten().enumerate() {
            *part = f32::from(be::u16(d, start + 0x14 + i * 2)? as i16) / 255.0;
        }
        let mut constants = [WHITE; 4];
        for (i, constant) in constants.iter_mut().enumerate() {
            *constant = colour(d, start + 0x2C + i * 4)?;
        }
        let flags = be::u32(d, start + 0x3C)?;
        let mut at = start + 0x40;
        let mut take = |size: usize| {
            at += size;
            at - size
        };

        let mut maps = Vec::new();
        for _ in 0..bits(flags, 0, 4) {
            let at = take(4);
            maps.push(Map { picture: be::u16(d, at)?.into(), wrap: [be::u8(d, at + 2)?, be::u8(d, at + 3)?] });
        }
        let moves = (0..bits(flags, 4, 4)).map(|_| floats(d, take(20))).collect::<Option<_>>()?;
        let coordinates = (0..bits(flags, 8, 4)).map(|_| be::u8(d, take(4) + 2)).collect::<Option<_>>()?;
        let mut from_corners = [true; 2];
        if bits(flags, 25, 1) == 1 {
            let at = take(4);
            from_corners = [be::u8(d, at)? != 0, be::u8(d, at + 1)? != 0];
        }
        let own = if bits(flags, 27, 1) == 1 { colour(d, take(4))? } else { WHITE };
        let mut swaps = [[0, 1, 2, 3]; 4];
        if bits(flags, 12, 1) == 1 {
            let at = take(4);
            for (i, swap) in swaps.iter_mut().enumerate() {
                let code = be::u8(d, at + i)?;
                *swap = std::array::from_fn(|c| usize::from(code >> (c * 2) & 3));
            }
        }
        // Indirect pictures, which the menus' layouts do not use.
        take(20 * bits(flags, 13, 2) + 4 * bits(flags, 15, 3));
        let stages = (0..bits(flags, 18, 5)).map(|_| Stage::read(d, take(16))).collect::<Option<_>>()?;
        take(4 * bits(flags, 23, 1));
        let mut adds = false;
        if bits(flags, 24, 1) == 1 {
            let at = take(4);
            adds = be::u8(d, at)? == 1 && be::u8(d, at + 2)? == 1;
        }
        Some(Material { name: be::cstr(d, start, 20)?, registers, constants, maps, moves, coordinates, colour: own, from_corners, swaps, stages, adds })
    }

    /// How much brighter than their colours the quad's corners make the picture; `None` where
    /// they do not colour it.
    pub fn corner_scale(&self) -> Option<f32> {
        match self.stages.last() {
            None => Some(1.0),
            Some(stage) if stage.multiplies_corners() => Some(stage.colour.scale),
            Some(_) => None,
        }
    }

    /// Works out a quad's picture at a size in pixels, without its corners' colours: straight
    /// alpha, 0 to 1.
    pub fn bake(&self, [w, h]: [usize; 2], uv: Corners<[f32; 2]>, pictures: &[Option<&Image>]) -> Vec<Colour> {
        let left_for_drawing = usize::from(self.corner_scale().is_some());
        let stages = &self.stages[..self.stages.len().saturating_sub(left_for_drawing)];
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let at = corner_mix(uv, (x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
                let pixel = if self.stages.is_empty() { self.plain(at, pictures) } else { self.run(stages, at, pictures) };
                pixels.push(pixel.map(|v| v.clamp(0.0, 1.0)));
            }
        }
        pixels
    }

    /// A material without stages: its picture goes from "black" to "white".
    fn plain(&self, at: [f32; 2], pictures: &[Option<&Image>]) -> Colour {
        if self.maps.is_empty() {
            return WHITE;
        }
        let picture = self.sample(0, 0, at, pictures);
        std::array::from_fn(|c| self.registers[0][c] + (self.registers[1][c] - self.registers[0][c]) * picture[c])
    }

    fn run(&self, stages: &[Stage], at: [f32; 2], pictures: &[Option<&Image>]) -> Colour {
        if stages.is_empty() {
            return WHITE;
        }
        let mut registers = [[0.0; 4], self.registers[0], self.registers[1], self.registers[2]];
        for stage in stages {
            let picture = if usize::from(stage.map) < self.maps.len() {
                let found = self.sample(stage.map.into(), stage.coordinate, at, pictures);
                self.swaps[stage.swap].map(|c| found[c])
            } else {
                WHITE
            };
            let colour_input = |input: u8, c: usize| match input {
                0..8 => registers[usize::from(input / 2)][if input % 2 == 0 { c } else { 3 }],
                8 => picture[c],
                9 => picture[3],
                10..=12 => 1.0,
                13 => 0.5,
                14 => self.constant(stage.colour.constant, c),
                _ => 0.0,
            };
            let alpha_input = |input: u8| match input & 7 {
                register @ 0..4 => registers[usize::from(register)][3],
                4 => picture[3],
                5 => 1.0,
                6 => self.constant(stage.alpha.constant, 3),
                _ => 0.0,
            };
            let colour: [f32; 3] = std::array::from_fn(|c| stage.colour.run(stage.colour.inputs.map(|input| colour_input(input, c))));
            let alpha = stage.alpha.run(stage.alpha.inputs.map(alpha_input));
            registers[stage.colour.to][..3].copy_from_slice(&colour);
            registers[stage.alpha.to][3] = alpha;
        }
        registers[0]
    }

    fn constant(&self, code: u8, c: usize) -> f32 {
        match code {
            0..8 => f32::from(8 - code) / 8.0,
            0x0C..0x10 => self.constants[usize::from(code - 0x0C)][c],
            0x10.. => self.constants[usize::from(code & 3)][usize::from((code - 0x10) / 4 & 3)],
            _ => 1.0,
        }
    }

    fn sample(&self, map: usize, coordinate: u8, at: [f32; 2], pictures: &[Option<&Image>]) -> Colour {
        const FIRST_MATRIX: u8 = 30;
        const ROWS_PER_MATRIX: u8 = 3;
        let Some(image) = pictures.get(map).copied().flatten() else { return WHITE };
        let coordinate = if coordinate == 0xFF { 0 } else { coordinate };
        let matrix = self.coordinates.get(usize::from(coordinate)).and_then(|matrix| matrix.checked_sub(FIRST_MATRIX));
        let moved = matrix.and_then(|matrix| self.moves.get(usize::from(matrix / ROWS_PER_MATRIX)));
        sample(image, moved.map_or(at, |moved| move_point(moved, at)), self.maps[map].wrap)
    }
}

/// The value at a point of a quad, from its corners.
pub fn corner_mix<const N: usize>(corners: Corners<[f32; N]>, s: f32, t: f32) -> [f32; N] {
    std::array::from_fn(|i| {
        let top = corners[0][i] + (corners[1][i] - corners[0][i]) * s;
        let bottom = corners[2][i] + (corners[3][i] - corners[2][i]) * s;
        top + (bottom - top) * t
    })
}

fn move_point(&[x, y, turn, scale_x, scale_y]: &[f32; 5], [u, v]: [f32; 2]) -> [f32; 2] {
    let (sin, cos) = turn.to_radians().sin_cos();
    let (u, v) = ((u - 0.5) * scale_x, (v - 0.5) * scale_y);
    [cos * u - sin * v + 0.5 + x, sin * u + cos * v + 0.5 + y]
}

fn wrapped(i: i32, n: i32, how: u8) -> i32 {
    match how {
        1 => i.rem_euclid(n),
        2 => {
            let i = i.rem_euclid(2 * n);
            if i < n { i } else { 2 * n - 1 - i }
        }
        _ => i.clamp(0, n - 1),
    }
}

fn sample(image: &Image, [u, v]: [f32; 2], wrap: [u8; 2]) -> Colour {
    let (w, h) = (image.width as i32, image.height as i32);
    if w == 0 || h == 0 {
        return WHITE;
    }
    let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
    let (left, top) = (x.floor(), y.floor());
    let mut out = [0.0; 4];
    for (dy, row) in [1.0 - (y - top), y - top].into_iter().enumerate() {
        for (dx, column) in [1.0 - (x - left), x - left].into_iter().enumerate() {
            let at = (wrapped(top as i32 + dy as i32, h, wrap[1]) * w + wrapped(left as i32 + dx as i32, w, wrap[0])) as usize * 4;
            for (part, &byte) in out.iter_mut().zip(&image.rgba[at..at + 4]) {
                *part += f32::from(byte) / 255.0 * row * column;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_wrap_as_asked() {
        assert_eq!([-1, 4].map(|i| wrapped(i, 4, 0)), [0, 3]);
        assert_eq!([-1, 4].map(|i| wrapped(i, 4, 1)), [3, 0]);
        assert_eq!([-1, 0, 3, 4, 7, 8].map(|i| wrapped(i, 4, 2)), [0, 0, 3, 3, 0, 0]);
    }

    #[test]
    fn a_stage_mixes_scales_and_clamps() {
        let stage = Combine { inputs: [0; 4], subtract: false, bias: 0.0, scale: 2.0, clamp: true, to: 0, constant: 0 };
        assert!((stage.run([0.0, 1.0, 0.25, 0.1]) - 0.7).abs() < 1e-6);
        assert_eq!(stage.run([1.0, 1.0, 0.0, 1.0]), 1.0);
    }
}
