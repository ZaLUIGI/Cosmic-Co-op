//! The game's own picture formats, read from and written back to a TPL file in place.

use sb4_assets::be;

use crate::image::{Plane, Rgba};

pub const I4: u32 = 0;
pub const I8: u32 = 1;
pub const RGB5A3: u32 = 5;

/// Where a TPL file's first picture is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Texture {
    pub w: usize,
    pub h: usize,
    pub format: u32,
    data: usize,
}

impl Texture {
    pub fn find(tpl: &[u8]) -> Option<Texture> {
        const MAGIC: u32 = 0x0020_AF30;
        if be::u32(tpl, 0)? != MAGIC {
            return None;
        }
        let picture = be::u32(tpl, be::u32(tpl, 8)? as usize)? as usize;
        let texture = Texture {
            h: be::u16(tpl, picture)?.into(),
            w: be::u16(tpl, picture + 2)?.into(),
            format: be::u32(tpl, picture + 4)?,
            data: be::u32(tpl, picture + 8)? as usize,
        };
        let bits = match texture.format {
            I4 => 4,
            I8 => 8,
            RGB5A3 => 16,
            _ => return None,
        };
        let (bw, bh) = texture.block();
        let len = texture.w.next_multiple_of(bw) * texture.h.next_multiple_of(bh) * bits / 8;
        tpl.get(texture.data..texture.data + len)?;
        Some(texture)
    }

    fn block(&self) -> (usize, usize) {
        match self.format {
            I4 => (8, 8),
            I8 => (8, 4),
            _ => (4, 4),
        }
    }

    /// Every pixel's place in the order the console stores them.
    fn pixels(&self) -> impl Iterator<Item = (usize, usize)> + use<> {
        let (w, h, (bw, bh)) = (self.w, self.h, self.block());
        (0..h).step_by(bh).flat_map(move |ty| {
            (0..w).step_by(bw).flat_map(move |tx| (0..bh).flat_map(move |y| (0..bw).map(move |x| (tx + x, ty + y))))
        })
    }

    fn inside(&self, x: usize, y: usize) -> bool {
        x < self.w && y < self.h
    }

    pub fn read_plane(&self, tpl: &[u8]) -> Plane {
        let mut plane = Plane::new(self.w, self.h);
        for (n, (x, y)) in self.pixels().enumerate().filter(|&(_, (x, y))| self.inside(x, y)) {
            let value = if self.format == I4 {
                f32::from(tpl[self.data + n / 2] >> (4 * (1 - n % 2)) & 15) / 15.0
            } else {
                f32::from(tpl[self.data + n]) / 255.0
            };
            plane.set(x, y, value);
        }
        plane
    }

    pub fn write_plane(&self, tpl: &mut [u8], plane: &Plane) {
        for (n, (x, y)) in self.pixels().enumerate() {
            let value = plane.get(x as i32, y as i32).clamp(0.0, 1.0);
            if self.format == I4 {
                let shift = 4 * (1 - n % 2);
                let byte = &mut tpl[self.data + n / 2];
                *byte = *byte & !(15 << shift) | ((value * 15.0).round() as u8) << shift;
            } else {
                tpl[self.data + n] = (value * 255.0).round() as u8;
            }
        }
    }

    pub fn read_colours(&self, tpl: &[u8]) -> Rgba {
        let mut image = Rgba::new(self.w, self.h);
        for (n, (x, y)) in self.pixels().enumerate().filter(|&(_, (x, y))| self.inside(x, y)) {
            let at = self.data + n * 2;
            let v = u16::from_be_bytes([tpl[at], tpl[at + 1]]);
            let part = |shift: u32, most: u16| f32::from(v >> shift & most) / f32::from(most);
            let (colour, a) = if v & 0x8000 != 0 {
                ([part(10, 31), part(5, 31), part(0, 31)], 1.0)
            } else {
                ([part(8, 15), part(4, 15), part(0, 15)], part(12, 7))
            };
            image.p[y * self.w + x] = [colour[0] * a, colour[1] * a, colour[2] * a, a];
        }
        image
    }

    pub fn write_colours(&self, tpl: &mut [u8], image: &Rgba) {
        for (n, (x, y)) in self.pixels().enumerate() {
            let value = if self.inside(x, y) { rgb5a3(image.p[y * self.w + x]) } else { 0 };
            tpl[self.data + n * 2..][..2].copy_from_slice(&value.to_be_bytes());
        }
    }
}

fn rgb5a3(pixel: [f32; 4]) -> u16 {
    let a = pixel[3].clamp(0.0, 1.0);
    let part = |c: usize, most: f32| if a > 0.0 { ((pixel[c] / a).clamp(0.0, 1.0) * most).round() as u16 } else { 0 };
    let alpha = (a * 7.0).round() as u16;
    if alpha >= 7 {
        0x8000 | part(0, 31.0) << 10 | part(1, 31.0) << 5 | part(2, 31.0)
    } else {
        alpha << 12 | part(0, 15.0) << 8 | part(1, 15.0) << 4 | part(2, 15.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_survive_being_written_and_read() {
        let texture = Texture { w: 5, h: 3, format: RGB5A3, data: 0 };
        let mut image = Rgba::new(5, 3);
        image.p[0] = [1.0, 0.0, 0.0, 1.0];
        image.p[5 + 4] = [0.0, 3.0 / 7.0, 0.0, 3.0 / 7.0];
        let mut tpl = vec![0; 8 * 4 * 2];
        texture.write_colours(&mut tpl, &image);
        let back = texture.read_colours(&tpl);
        for (a, b) in image.p.iter().flatten().zip(back.p.iter().flatten()) {
            assert!((a - b).abs() < 1e-5);
        }
    }

    #[test]
    fn four_bit_pixels_share_a_byte() {
        let texture = Texture { w: 8, h: 8, format: I4, data: 0 };
        let mut plane = Plane::new(8, 8);
        plane.set(0, 0, 1.0);
        plane.set(1, 0, 0.2);
        let mut tpl = vec![0; 32];
        texture.write_plane(&mut tpl, &plane);
        assert_eq!(tpl[0], 0xF3);
        assert_eq!(texture.read_plane(&tpl).v, plane.v);
    }
}
