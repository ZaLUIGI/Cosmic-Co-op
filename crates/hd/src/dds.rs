//! The pack's texture files: DDS with the DX10 extension header, holding BC7 blocks, plain RGBA8
//! pixels or, for a surface's normals (see `sb4-hd-pack maps`), BC5 blocks, and every mip level
//! from the largest down.

/// How the pixels of a level are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// BC7 (`DXGI_FORMAT_BC7_UNORM`): 16 bytes per 4x4 block, partial blocks padded.
    Bc7,
    /// `DXGI_FORMAT_R8G8B8A8_UNORM`: 4 bytes per pixel.
    Rgba8,
    /// BC5 (`DXGI_FORMAT_BC5_UNORM`): two channels, 16 bytes per 4x4 block. A normal map's x and
    /// y.
    Bc5,
}

impl Format {
    fn dxgi(self) -> u32 {
        match self {
            Format::Bc7 => 98,
            Format::Rgba8 => 28,
            Format::Bc5 => 83,
        }
    }

    /// Bytes one level of the given size takes.
    pub fn level_size(self, width: u32, height: u32) -> usize {
        match self {
            Format::Bc7 | Format::Bc5 => width.div_ceil(4) as usize * height.div_ceil(4) as usize * 16,
            Format::Rgba8 => width as usize * height as usize * 4,
        }
    }
}

/// A texture with its mip chain; level `i` is `max(width >> i, 1)` by `max(height >> i, 1)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Texture {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub levels: Vec<Vec<u8>>,
}

impl Texture {
    pub fn level_dims(&self, level: usize) -> (u32, u32) {
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }
}

const MAGIC: &[u8; 4] = b"DDS ";
const HEADER_SIZE: usize = 4 + 124 + 20;
/// Largest side accepted when reading, as a guard against corrupt files.
const MAX_SIDE: u32 = 16384;

fn put(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn get(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

pub fn write(texture: &Texture) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_SIZE + texture.levels.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(MAGIC);
    put(&mut out, 124);
    // CAPS | HEIGHT | WIDTH | PIXELFORMAT | MIPMAPCOUNT | LINEARSIZE
    put(&mut out, 0x1 | 0x2 | 0x4 | 0x1000 | 0x20000 | 0x80000);
    put(&mut out, texture.height);
    put(&mut out, texture.width);
    put(&mut out, texture.format.level_size(texture.width, texture.height) as u32);
    put(&mut out, 0); // depth
    put(&mut out, texture.levels.len() as u32);
    for _ in 0..11 {
        put(&mut out, 0);
    }
    // Pixel format: FOURCC "DX10", the format itself is in the extension header.
    put(&mut out, 32);
    put(&mut out, 0x4);
    out.extend_from_slice(b"DX10");
    for _ in 0..5 {
        put(&mut out, 0);
    }
    // TEXTURE | MIPMAP | COMPLEX
    put(&mut out, 0x1000 | 0x40_0000 | 0x8);
    for _ in 0..4 {
        put(&mut out, 0);
    }
    // DX10 header: format, 2D, no flags, one element, straight alpha.
    put(&mut out, texture.format.dxgi());
    put(&mut out, 3);
    put(&mut out, 0);
    put(&mut out, 1);
    put(&mut out, 1);
    for level in &texture.levels {
        out.extend_from_slice(level);
    }
    out
}

/// Reads a file written by [`write`]; `None` for anything else, or a file cut short.
pub fn read(d: &[u8]) -> Option<Texture> {
    if d.get(..4)? != MAGIC || get(d, 4)? != 124 || d.get(84..88)? != b"DX10" {
        return None;
    }
    let height = get(d, 12)?;
    let width = get(d, 16)?;
    let count = get(d, 28)?.max(1) as usize;
    let format = match get(d, 128)? {
        98 => Format::Bc7,
        28 => Format::Rgba8,
        83 => Format::Bc5,
        _ => return None,
    };
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    if count > crate::mip_chain_length(width, height) as usize {
        return None;
    }
    let mut levels = Vec::with_capacity(count);
    let mut at = HEADER_SIZE;
    for level in 0..count {
        let size = format.level_size((width >> level).max(1), (height >> level).max(1));
        levels.push(d.get(at..at + size)?.to_vec());
        at += size;
    }
    Some(Texture { format, width, height, levels })
}

/// One 4x4 block of BC5 as RGBA8 pixels, 16 bytes a row: its two channels in red and green, blue
/// 0 and alpha whole.
pub fn bc5_block(packed: &[u8], block: &mut [u8; 64]) {
    let mut two = [0u8; 32];
    bcdec_rs::bc5(packed, &mut two, 8, false);
    for (texel, pair) in block.chunks_exact_mut(4).zip(two.chunks_exact(2)) {
        texel.copy_from_slice(&[pair[0], pair[1], 0, 255]);
    }
}

/// One level as RGBA8 pixels, decoding BC7 or BC5 when needed (BC5's two channels in red and
/// green).
pub fn level_rgba(texture: &Texture, level: usize) -> Option<Vec<u8>> {
    let data = texture.levels.get(level)?;
    let (w, h) = texture.level_dims(level);
    match texture.format {
        Format::Rgba8 => Some(data.clone()),
        Format::Bc7 | Format::Bc5 => {
            let (bw, bh) = (w.div_ceil(4) as usize, h.div_ceil(4) as usize);
            let mut out = vec![0u8; w as usize * h as usize * 4];
            let mut block = [0u8; 64];
            for by in 0..bh {
                for bx in 0..bw {
                    let i = by * bw + bx;
                    match texture.format {
                        Format::Bc5 => bc5_block(&data[i * 16..i * 16 + 16], &mut block),
                        _ => bcdec_rs::bc7(&data[i * 16..i * 16 + 16], &mut block, 16),
                    }
                    for y in 0..4 {
                        let py = by * 4 + y;
                        if py >= h as usize {
                            break;
                        }
                        for x in 0..4 {
                            let px = bx * 4 + x;
                            if px >= w as usize {
                                break;
                            }
                            let o = (py * w as usize + px) * 4;
                            out[o..o + 4].copy_from_slice(&block[y * 16 + x * 4..y * 16 + x * 4 + 4]);
                        }
                    }
                }
            }
            Some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let t = Texture {
            format: Format::Rgba8,
            width: 5,
            height: 3,
            levels: vec![vec![1; 5 * 3 * 4], vec![2; 2 * 4], vec![3; 4]],
        };
        assert_eq!(read(&write(&t)), Some(t.clone()));
        let b = Texture { format: Format::Bc7, width: 6, height: 6, levels: vec![vec![9; 64], vec![8; 16], vec![7; 16]] };
        assert_eq!(read(&write(&b)), Some(b));
        let n = Texture { format: Format::Bc5, width: 6, height: 6, levels: vec![vec![5; 64], vec![4; 16], vec![3; 16]] };
        assert_eq!(read(&write(&n)), Some(n));
        let bytes = write(&t);
        assert_eq!(read(&bytes[..bytes.len() - 1]), None);
        assert_eq!(read(b"DDS nonsense"), None);
    }

    #[test]
    fn bc7_decodes() {
        // Mode 6 block, both endpoints opaque white: every pixel decodes to white.
        let mut block = [0u8; 16];
        block[0] = 0x40; // mode 6
        // Endpoints R0 R1 G0 G1 B0 B1 A0 A1 (7 bits each) all 0x7F, p-bits 1.
        let mut bits: u128 = 0x40;
        let mut pos = 7;
        for _ in 0..8 {
            bits |= 0x7F << pos;
            pos += 7;
        }
        bits |= 1 << pos; // p-bit 0
        bits |= 1 << (pos + 1); // p-bit 1
        block.copy_from_slice(&bits.to_le_bytes());
        let t = Texture { format: Format::Bc7, width: 3, height: 2, levels: vec![block.to_vec()] };
        assert_eq!(level_rgba(&t, 0), Some(vec![255; 3 * 2 * 4]));
    }

    #[test]
    fn bc5_decodes() {
        // Each channel's half of a block: its two ends, then sixteen picks of three bits, all of
        // the first end here. Red 200 all over, green 40.
        let mut block = [0u8; 16];
        (block[0], block[1], block[8], block[9]) = (200, 10, 40, 10);
        let t = Texture { format: Format::Bc5, width: 5, height: 4, levels: vec![[block, block].concat()] };
        let texels = level_rgba(&t, 0).unwrap();
        assert_eq!(texels.len(), 5 * 4 * 4);
        assert!(texels.chunks_exact(4).all(|p| p == [200, 40, 0, 255]), "{:?}", &texels[..8]);
    }
}
