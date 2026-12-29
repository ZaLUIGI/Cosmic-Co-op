//! A test card: GX commands that draw what the game itself seldom or never draws, so that
//! the renderer's lines, points and emboss can be looked at, and compared between its generic
//! and specialised pipelines, in a running game (`SB4_GX_CARD=1` draws it over every picture
//! shown: see `CommandStream`).
//!
//! The card is 640 by 456, the picture's own size, and holds, on a dark plate:
//!
//! - top left, four coloured squares, which are copied from the framebuffer into a 32×32
//!   texture that the textured parts below use;
//! - four fans of white lines, 1, 3, 6 and 10 pixels wide, each with spokes at 0°, 30°, 45°,
//!   60°, 90° and 135°: a line's ends are cut square to the screen, and a spoke steeper than 45°
//!   is widened sideways, any other up and down;
//! - a zigzag strip 2 pixels wide whose colour runs from red to blue, and two see-through
//!   lines crossing it;
//! - a line across and a line down, 8 pixels wide, with the texture laid across their width
//!   by the line's texture offset (a whole texture);
//! - points of 1, 3, 6, 10 and 20 pixels, then textured points 32 pixels in size: the whole
//!   texture (offset one), its top left quarter (offset a half), and its middle (offset a half
//!   from a quarter in);
//! - an embossed rectangle: the texture, less the same texture moved towards a light to the
//!   right and below, plus grey, which leaves grey where the texture is flat and a bright or
//!   dark rim along the edges of its squares.

/// Where the card's texture is copied to. Nothing is written there (see `CommandStream`): the
/// address only names the copy, which is dropped again as soon as the card is drawn.
pub const TEXTURE_ADDRESS: u32 = 0x0000_4000;

/// The texture's size in texels.
pub const TEXTURE_SIZE: u32 = 32;

/// GX's offset of framebuffer coordinates in the scissor and viewport registers.
const XY_OFFSET: u32 = 342;

/// Vertex format 7, which the card sets up for itself.
const VAT: u8 = 7;

const QUADS: u8 = 0x80;
const LINES: u8 = 0xA8;
const LINE_STRIP: u8 = 0xB0;
const POINTS: u8 = 0xB8;

#[derive(Default)]
struct Commands {
    bytes: Vec<u8>,
    /// The vertices of the draw being written have the three normal vectors.
    with_normals: bool,
}

/// A vertex: where it is on the card, its colour and its texture coordinate.
#[derive(Clone, Copy)]
struct V {
    at: [f32; 2],
    color: [u8; 4],
    st: [f32; 2],
}

fn v(x: f32, y: f32, color: [u8; 4]) -> V {
    V { at: [x, y], color, st: [0.0; 2] }
}

fn vt(x: f32, y: f32, s: f32, t: f32) -> V {
    V { at: [x, y], color: WHITE, st: [s, t] }
}

const WHITE: [u8; 4] = [255; 4];

/// How far the embossed texture moves for a light straight along the binormal or tangent, as
/// a share of the texture (an eighth of a texel short of a whole one, so that nothing lands
/// on a texel's edge).
pub const EMBOSS_REACH: f32 = 0.875 / TEXTURE_SIZE as f32;

impl Commands {
    fn bp(&mut self, register: u8, value: u32) {
        self.bytes.push(0x61);
        self.bytes.extend((u32::from(register) << 24 | value & 0xFF_FFFF).to_be_bytes());
    }

    fn cp(&mut self, register: u8, value: u32) {
        self.bytes.extend([0x08, register]);
        self.bytes.extend(value.to_be_bytes());
    }

    fn xf(&mut self, address: u16, words: &[u32]) {
        self.bytes.push(0x10);
        self.bytes.extend(((words.len() as u32 - 1) << 16 | u32::from(address)).to_be_bytes());
        for w in words {
            self.bytes.extend(w.to_be_bytes());
        }
    }

    fn xf_f32(&mut self, address: u16, values: &[f32]) {
        let words: Vec<u32> = values.iter().map(|f| f.to_bits()).collect();
        self.xf(address, &words);
    }

    fn draw(&mut self, primitive: u8, vertices: &[V]) {
        self.bytes.push(primitive | VAT);
        self.bytes.extend((vertices.len() as u16).to_be_bytes());
        for vertex in vertices {
            for f in [vertex.at[0], vertex.at[1], 0.0] {
                self.bytes.extend(f.to_be_bytes());
            }
            if self.with_normals {
                // The surface faces the viewer; its binormal runs along s (to the right) and
                // its tangent along t (down the card), each as long as the texture is to move.
                for f in [0.0, 0.0, 1.0, EMBOSS_REACH, 0.0, 0.0, 0.0, EMBOSS_REACH, 0.0] {
                    self.bytes.extend(f.to_be_bytes());
                }
            }
            self.bytes.extend(vertex.color);
            for f in vertex.st {
                self.bytes.extend(f.to_be_bytes());
            }
        }
    }

    fn quad(&mut self, x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) {
        self.draw(QUADS, &[v(x, y, color), v(x + w, y, color), v(x + w, y + h, color), v(x, y + h, color)]);
    }

    /// Which attributes a vertex has: its position, colour and one texture coordinate, and
    /// with `normals` the normal, binormal and tangent as well.
    fn layout(&mut self, normals: bool) {
        self.with_normals = normals;
        self.cp(0x50, 1 << 9 | u32::from(normals) << 11 | 1 << 13);
        self.cp(0x60, 1);
    }

    /// One stage that shows the vertex colour, or with `textured` the texture times it.
    fn material(&mut self, textured: bool, blend: bool) {
        self.xf(0x103F, &[u32::from(textured)]);
        self.bp(0x00, u32::from(textured) | 1 << 4);
        self.bp(0x28, if textured { 1 << 6 } else { 0 });
        // Colour: d + (1 - c) * a + c * b, held between 0 and 1. Vertex colour alone is d;
        // texture times vertex colour is b and c.
        self.bp(0xC0, if textured { 0x8_F8AF } else { 0x8_FFFA });
        self.bp(0xC1, if textured { 0x8_F2F0 } else { 0x8_FFD0 });
        // Blend by the colour's own alpha, or not at all; colour and alpha are both written.
        self.bp(0x41, if blend { 0x4B9 } else { 0x18 });
    }

    /// The width of lines and the size of points, in sixths of a pixel, and their texture
    /// offsets (0 none, 1 a sixteenth, 2 an eighth, 3 a quarter, 4 a half, 5 all of the texture).
    fn sizes(&mut self, line: u32, line_offset: u32, point: u32, point_offset: u32) {
        self.bp(0x22, line | point << 8 | line_offset << 16 | point_offset << 19);
    }
}

/// The card's commands. They leave every register they touch changed: the stream that runs
/// them puts the registers back.
pub fn commands() -> Vec<u8> {
    let mut c = Commands::default();

    // The card's own space: x to the right and y down, in framebuffer pixels, flat.
    c.xf_f32(0x101A, &[320.0, -228.0, 16_777_215.0, XY_OFFSET as f32 + 320.0, XY_OFFSET as f32 + 228.0, 16_777_215.0]);
    c.xf_f32(0x1020, &[2.0 / 640.0, -1.0, -2.0 / 456.0, 1.0, 0.0, -0.5]);
    c.xf(0x1026, &[1]);
    c.bp(0x20, XY_OFFSET << 12 | XY_OFFSET);
    c.bp(0x21, (XY_OFFSET + 639) << 12 | (XY_OFFSET + 455));
    c.bp(0x59, XY_OFFSET / 2 << 10 | XY_OFFSET / 2);
    // Position matrix 0, its normal matrix and texture matrix 30: all the identity.
    c.xf_f32(0x0000, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    c.xf_f32(0x0400, &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
    c.xf_f32(30 * 4, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let indices = [30 << 6 | 30 << 12 | 30 << 18 | 30 << 24, 30 | 30 << 6 | 30 << 12 | 30 << 18];
    c.cp(0x30, indices[0]);
    c.cp(0x40, indices[1]);
    c.xf(0x1018, &indices);
    // Vertex format 7: positions x, y, z, three normal vectors, RGBA colours and s, t, all
    // floats (but the colours' bytes).
    c.cp(0x70 + VAT, 1 | 4 << 1 | 1 << 9 | 4 << 10 | 1 << 13 | 5 << 14 | 1 << 21 | 4 << 22);
    c.cp(0x80 + VAT, 0);
    c.cp(0x90 + VAT, 0);
    // One colour channel, the vertex's own colour unlit; texture coordinates 0 and 1 from
    // the vertex's first, with no second matrix.
    c.xf(0x1009, &[1]);
    c.xf(0x100E, &[1, 1, 1, 1]);
    c.xf(0x1012, &[0]);
    c.xf(0x1040, &[5 << 7, 1 << 4]);
    // No indirect texturing, depth test, depth texture or fog; everything passes the alpha
    // test; the first swap table leaves the channels in place.
    c.bp(0x10, 0);
    c.bp(0x11, 0);
    c.bp(0x40, 0);
    c.bp(0x42, 0);
    c.bp(0xF3, 0x3F_0000);
    c.bp(0xF5, 0);
    c.bp(0xF1, 0);
    c.bp(0xF6, 4);
    c.bp(0xF7, 0xE);
    c.layout(false);
    c.material(false, false);

    // The plate, and the four squares the texture is made of.
    c.quad(40.0, 56.0, 560.0, 344.0, [16, 16, 40, 255]);
    let h = TEXTURE_SIZE as f32 / 2.0;
    c.quad(48.0, 64.0, h, h, [255, 0, 0, 255]);
    c.quad(48.0 + h, 64.0, h, h, [0, 255, 0, 255]);
    c.quad(48.0, 64.0 + h, h, h, [0, 0, 255, 255]);
    c.quad(48.0 + h, 64.0 + h, h, h, [255, 255, 0, 255]);
    // Copied as RGB565 with no filter, and bound to texture unit 0: clamped, filtered linearly.
    c.bp(0x53, 0x59_5000);
    c.bp(0x54, 0x00_0015);
    c.bp(0x49, 48 | 64 << 10);
    c.bp(0x4A, (TEXTURE_SIZE - 1) | (TEXTURE_SIZE - 1) << 10);
    c.bp(0x4B, TEXTURE_ADDRESS >> 5);
    c.bp(0x4D, TEXTURE_SIZE / 4);
    c.bp(0x52, 4 << 4 | 3 | 1 << 16);
    c.bp(0x80, 1 << 4 | 4 << 5);
    c.bp(0x84, 0);
    c.bp(0x88, (TEXTURE_SIZE - 1) | (TEXTURE_SIZE - 1) << 10 | 4 << 20);
    c.bp(0x94, TEXTURE_ADDRESS >> 5);
    // The rasterizer's scale of both coordinates: the texture's size, less one.
    for register in 0x30..0x34 {
        c.bp(register, TEXTURE_SIZE - 1);
    }

    // Fans of lines 1, 3, 6 and 10 pixels wide.
    for (i, width) in [6, 18, 36, 60].into_iter().enumerate() {
        c.sizes(width, 0, 6, 0);
        let (x, y) = (130.0 + 110.0 * i as f32, 150.0);
        let spokes: Vec<V> = [0.0f32, 30.0, 45.0, 60.0, 90.0, 135.0]
            .iter()
            .flat_map(|degrees| {
                let (sin, cos) = degrees.to_radians().sin_cos();
                [v(x + 8.0 * cos, y - 8.0 * sin, WHITE), v(x + 44.0 * cos, y - 44.0 * sin, WHITE)]
            })
            .collect();
        c.draw(LINES, &spokes);
    }
    // A zigzag strip, red to blue, and two see-through lines over it.
    c.sizes(12, 0, 6, 0);
    let zigzag: Vec<V> = (0..9u8).map(|i| v(64.0 + 20.0 * i as f32, if i % 2 == 0 { 236.0 } else { 212.0 }, [255 - 30 * i, 40, 30 * i, 255])).collect();
    c.draw(LINE_STRIP, &zigzag);
    c.material(false, true);
    c.sizes(30, 0, 6, 0);
    c.draw(LINES, &[v(60.0, 216.0, [255, 255, 255, 128]), v(228.0, 232.0, [255, 255, 255, 128]), v(144.0, 204.0, [0, 255, 255, 128]), v(144.0, 244.0, [0, 255, 255, 128])]);

    // Lines 8 pixels wide with the texture across them: one across the card, one down it.
    c.material(true, false);
    c.bp(0x30, (TEXTURE_SIZE - 1) | 1 << 18);
    c.sizes(48, 5, 6, 0);
    c.draw(LINES, &[vt(280.0, 216.0, 0.0, 0.0), vt(400.0, 216.0, 0.0, 1.0), vt(440.0, 204.0, 0.0, 0.0), vt(440.0, 244.0, 0.0, 1.0)]);
    c.bp(0x30, TEXTURE_SIZE - 1);

    // Points of 1, 3, 6, 10 and 20 pixels.
    c.material(false, false);
    for (i, size) in [6, 18, 36, 60, 120].into_iter().enumerate() {
        c.sizes(6, 0, size, 0);
        c.draw(POINTS, &[v(70.0 + 30.0 * i as f32, 290.0, [255, 200, 0, 255])]);
    }
    // Textured points 32 pixels in size: all of the texture, a quarter of it, its middle.
    c.material(true, false);
    c.bp(0x30, (TEXTURE_SIZE - 1) | 1 << 19);
    c.sizes(6, 0, 192, 5);
    c.draw(POINTS, &[vt(250.0, 290.0, 0.0, 0.0)]);
    c.sizes(6, 0, 192, 4);
    c.draw(POINTS, &[vt(300.0, 290.0, 0.0, 0.0), vt(350.0, 290.0, 0.25, 0.25)]);
    c.bp(0x30, TEXTURE_SIZE - 1);

    // Emboss: two stages over a rectangle three times the texture's size. The first takes the
    // texture at coordinate 0; the second takes away the texture at coordinate 1, which is
    // coordinate 0 moved towards light 0, and adds a half.
    c.layout(true);
    c.xf(0x103F, &[2]);
    c.bp(0x00, 2 | 1 << 4 | 1 << 10);
    c.bp(0x28, 1 << 6 | (1 << 3 | 1 << 6) << 12);
    c.bp(0xC0, 0x8_FFF8);
    c.bp(0xC1, 0x8_FFD0);
    c.bp(0xC2, 0xD_8FF0);
    c.bp(0xC3, 0x8_FFD0);
    c.bp(0x41, 0x18);
    // The light is far off to the right and below, level with the card: every part of the
    // rectangle sees it in all but the same direction, (0.8, 0.6, 0).
    let (x, y, size) = (430.0, 270.0, 3.0 * TEXTURE_SIZE as f32);
    c.xf_f32(0x060A, &[x + 80_000.0, y + 60_000.0, 0.0]);
    c.draw(QUADS, &[vt(x, y, 0.0, 0.0), vt(x + size, y, 1.0, 0.0), vt(x + size, y + size, 1.0, 1.0), vt(x, y + size, 0.0, 1.0)]);
    c.bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_is_whole_commands() {
        let bytes = commands();
        // Register loads and draws only, each of the length its head says.
        let mut c = Commands::default();
        c.draw(QUADS, &[v(0.0, 0.0, WHITE)]);
        let plain = c.bytes.len() - 3;
        c.bytes.clear();
        c.with_normals = true;
        c.draw(QUADS, &[v(0.0, 0.0, WHITE)]);
        let with_normals = c.bytes.len() - 3;
        assert_eq!((plain, with_normals), (12 + 4 + 8, 12 + 36 + 4 + 8));
        let (mut at, mut normals, mut draws) = (0, false, 0);
        while at < bytes.len() {
            at += match bytes[at] {
                0x61 => 5,
                0x08 => {
                    if bytes[at + 1] == 0x50 {
                        normals = bytes[at + 4] & 0x18 != 0;
                    }
                    6
                }
                0x10 => 5 + 4 * (u16::from_be_bytes([bytes[at + 1], bytes[at + 2]]) as usize + 1),
                op if op & 0x80 != 0 && op & 7 == VAT => {
                    draws += 1;
                    3 + u16::from_be_bytes([bytes[at + 1], bytes[at + 2]]) as usize * if normals { with_normals } else { plain }
                }
                other => panic!("command {other:#x} at {at}"),
            };
        }
        assert_eq!(at, bytes.len());
        assert_eq!(draws, 5 + 4 + 2 + 1 + 5 + 2 + 1);
    }
}
