//! BTI textures: standalone `.bti` files and the `TEX1` texture section of 3D models
//! (`.bdl` / `.bmd`), which stores the same 32-byte headers.

use super::{Image, be, gxtex};

const HEADER_LEN: usize = 0x20;
const MAX_TEXTURES: usize = 1024;

/// Decodes the texture whose header starts at `header`. Pixel and palette offsets in the header
/// are relative to the header itself.
fn decode_at(data: &[u8], header: usize) -> Option<Image> {
    let format = be::u8(data, header)? as u32;
    let width = be::u16(data, header + 0x02)? as u32;
    let height = be::u16(data, header + 0x04)? as u32;
    let tlut_format = be::u8(data, header + 0x09)? as u32;
    let palette_count = be::u16(data, header + 0x0A)? as usize;
    let palette_offset = be::u32(data, header + 0x0C)? as usize;
    let data_offset = be::u32(data, header + 0x1C)? as usize;
    if data_offset == 0 {
        return None;
    }
    let pixels = data.get(header.checked_add(data_offset)?..)?;
    let palette = if gxtex::is_indexed(format) {
        let tlut = data.get(header.checked_add(palette_offset)?..)?;
        Some(gxtex::decode_palette(tlut_format, tlut, palette_count)?)
    } else {
        None
    };
    let rgba = gxtex::decode(format, width, height, pixels, palette.as_deref())?;
    Some(Image {
        name: String::new(),
        width,
        height,
        rgba,
        format,
        hd: Image::hd_copy(format, width, height, pixels),
    })
}

/// Decodes a standalone `.bti` file.
pub fn decode(data: &[u8], name: &str) -> Option<Image> {
    let mut image = decode_at(data, 0)?;
    image.name = name.to_string();
    Some(image)
}

pub fn is_model(data: &[u8]) -> bool {
    data.len() >= 0x20
        && &data[..4] == b"J3D2"
        && matches!(&data[4..8], b"bmd3" | b"bdl4" | b"bmd2")
}

/// Decodes every texture in a model's `TEX1` section. Textures that cannot be decoded are
/// skipped; a file without the section gives an empty list.
pub fn decode_model_textures(data: &[u8], model_name: &str) -> Vec<Image> {
    let mut out = Vec::new();
    if !is_model(data) {
        return out;
    }
    let Some(section_count) = be::u32(data, 0x0C) else {
        return out;
    };
    let mut offset = 0x20usize;
    for _ in 0..section_count.min(64) {
        let (Some(magic), Some(size)) = (data.get(offset..offset + 4), be::u32(data, offset + 4))
        else {
            break;
        };
        if magic == b"TEX1" {
            read_tex1(data, offset, model_name, &mut out);
            break;
        }
        if size < 8 {
            break;
        }
        offset = match offset.checked_add(size as usize) {
            Some(next) => next,
            None => break,
        };
    }
    out
}

fn read_tex1(data: &[u8], section: usize, model_name: &str, out: &mut Vec<Image>) -> Option<()> {
    let count = be::u16(data, section + 0x08)? as usize;
    let headers = section.checked_add(be::u32(data, section + 0x0C)? as usize)?;
    let names = be::u32(data, section + 0x10)
        .filter(|o| *o != 0)
        .and_then(|o| read_name_table(data, section + o as usize));
    for i in 0..count.min(MAX_TEXTURES) {
        if let Some(mut image) = decode_at(data, headers + i * HEADER_LEN) {
            let texture = names
                .as_ref()
                .and_then(|n| n.get(i))
                .cloned()
                .unwrap_or_else(|| i.to_string());
            image.name = format!("{model_name}:{texture}");
            out.push(image);
        }
    }
    Some(())
}

/// A JSystem name table: a count, then (hash, offset) pairs, then the strings.
fn read_name_table(data: &[u8], table: usize) -> Option<Vec<String>> {
    let count = be::u16(data, table)? as usize;
    let mut out = Vec::with_capacity(count.min(MAX_TEXTURES));
    for i in 0..count.min(MAX_TEXTURES) {
        let offset = be::u16(data, table + 4 + i * 4 + 2)? as usize;
        out.push(be::cstr(data, table + offset, 128)?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::encode::{TextureSpec, bti_build, model_build};
    use super::*;

    fn gradient(w: u32, h: u32, tint: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = ((x + y) * 255 / (w + h - 2)) as u32;
                out.extend_from_slice(&[
                    (v * tint[0] as u32 / 255) as u8,
                    (v * tint[1] as u32 / 255) as u8,
                    (v * tint[2] as u32 / 255) as u8,
                    255,
                ]);
            }
        }
        out
    }

    #[test]
    fn standalone_file_decodes() {
        let px = gradient(16, 8, [255, 128, 0]);
        let file = bti_build(&TextureSpec {
            name: "x",
            width: 16,
            height: 8,
            format: gxtex::RGBA8,
            rgba: &px,
        });
        let image = decode(&file, "Sky.bti").unwrap();
        assert_eq!(
            (image.width, image.height, image.name.as_str()),
            (16, 8, "Sky.bti")
        );
        assert_eq!(image.rgba, px);
    }

    #[test]
    fn model_textures_decode_with_their_names() {
        let a = gradient(32, 32, [40, 80, 255]);
        let b = gradient(8, 4, [255, 255, 255]);
        let file = model_build(&[
            TextureSpec {
                name: "Nebula",
                width: 32,
                height: 32,
                format: gxtex::RGBA8,
                rgba: &a,
            },
            TextureSpec {
                name: "Stars",
                width: 8,
                height: 4,
                format: gxtex::RGBA8,
                rgba: &b,
            },
        ]);
        assert!(is_model(&file));
        let images = decode_model_textures(&file, "GalaxySky.bdl");
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].name, "GalaxySky.bdl:Nebula");
        assert_eq!(images[0].rgba, a);
        assert_eq!(images[1].name, "GalaxySky.bdl:Stars");
        assert_eq!(images[1].rgba, b);
    }

    #[test]
    fn damaged_files_never_panic() {
        assert!(decode(&[0; 16], "x").is_none());
        assert!(decode_model_textures(&[0; 64], "x").is_empty());
        let a = gradient(8, 8, [255, 0, 0]);
        let file = model_build(&[TextureSpec {
            name: "T",
            width: 8,
            height: 8,
            format: gxtex::RGBA8,
            rgba: &a,
        }]);
        for cut in (0..file.len()).step_by(3) {
            let _ = decode_model_textures(&file[..cut], "x");
        }
        for i in 0x20..file.len().min(0x90) {
            let mut bad = file.clone();
            bad[i] ^= 0xFF;
            let _ = decode_model_textures(&bad, "x");
        }
    }
}
