//! Small file helpers.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// Writes 8-bit RGBA pixels as a PNG.
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(path)?), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
    writer
        .write_image_data(rgba)
        .map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)
}

/// Writes mono samples in -1.0..1.0 as a 16-bit WAV.
pub fn write_wav(path: &Path, sample_rate: u32, samples: &[f32]) -> std::io::Result<()> {
    write_wav_channels(path, sample_rate, 1, samples)
}

/// Writes interleaved samples in -1.0..1.0 as a 16-bit WAV.
pub fn write_wav_channels(
    path: &Path,
    sample_rate: u32,
    channels: u16,
    samples: &[f32],
) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let data_len = (samples.len() * 2) as u32;
    let block = channels * 2;
    let mut out = BufWriter::new(File::create(path)?);
    out.write_all(b"RIFF")?;
    out.write_all(&(36 + data_len).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&channels.to_le_bytes())?;
    out.write_all(&sample_rate.to_le_bytes())?;
    out.write_all(&(sample_rate * block as u32).to_le_bytes())?;
    out.write_all(&block.to_le_bytes())?;
    out.write_all(&16u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&data_len.to_le_bytes())?;
    for s in samples {
        out.write_all(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())?;
    }
    out.flush()
}

/// Shortens `text` to at most `max` characters by replacing its middle with "...".
pub fn elide_middle(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max || max < 5 {
        return text.to_string();
    }
    let keep = max - 3;
    let head = keep / 3;
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push_str("...");
    out.extend(&chars[chars.len() - tail..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elide_keeps_both_ends() {
        assert_eq!(elide_middle("short", 10), "short");
        let long = r"C:\Users\Someone\Games\Extracted\My Game Folder";
        let cut = elide_middle(long, 24);
        assert_eq!(cut.chars().count(), 24);
        assert!(cut.starts_with(r"C:\User"));
        assert!(cut.ends_with("Game Folder"));
        assert!(cut.contains("..."));
    }

    #[test]
    fn wav_header_is_well_formed() {
        let path =
            std::env::temp_dir().join(format!("sb4-launcher-wav-{}.wav", std::process::id()));
        write_wav(&path, 8000, &[0.0, 0.5, -0.5, 1.0]).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(bytes.len(), 44 + 8);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 8000);
        assert_eq!(i16::from_le_bytes(bytes[50..52].try_into().unwrap()), 32767);
    }

    #[test]
    fn an_unchanged_icon_is_not_written_again() {
        let path =
            std::env::temp_dir().join(format!("sb4-launcher-ico-{}.ico", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let red: Vec<u8> = [255, 0, 0, 255].repeat(4);
        let blue: Vec<u8> = [0, 0, 255, 255].repeat(4);
        write_ico(&path, 2, &red).unwrap();
        let first = std::fs::read(&path).unwrap();
        // Seven sizes, the count in the header.
        assert_eq!(first[..6], [0, 0, 1, 0, 7, 0]);

        // Nothing can write to the file now, so the same picture succeeds only by leaving it
        // alone, and another picture fails.
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions.clone()).unwrap();
        // (Where the system lets this process write it all the same, as Linux does its
        // administrator, there is nothing to see.)
        let held = std::fs::OpenOptions::new().write(true).open(&path).is_err();
        let same = write_ico(&path, 2, &red);
        let other = write_ico(&path, 2, &blue);
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&path, permissions).unwrap();
        assert!(same.is_ok(), "the same icon again: {same:?}");
        if held {
            assert!(other.is_err(), "a read-only file took another icon");
            assert_eq!(std::fs::read(&path).unwrap(), first);
        } else {
            write_ico(&path, 2, &red).unwrap();
        }

        // Writable again, another picture replaces it.
        write_ico(&path, 2, &blue).unwrap();
        assert_ne!(std::fs::read(&path).unwrap(), first);
        let _ = std::fs::remove_file(&path);
    }
}

/// `rgba` (a square picture `side` across) resized to `to` across: averaged when made smaller,
/// blended between pixels when made larger. Colour is weighted by opacity so edges stay clean.
pub fn resize_square(rgba: &[u8], side: u32, to: u32) -> Vec<u8> {
    let (side, to) = (side as usize, to as usize);
    let at = |x: usize, y: usize| -> [f32; 4] {
        let i = (y.min(side - 1) * side + x.min(side - 1)) * 4;
        let a = rgba[i + 3] as f32;
        [rgba[i] as f32 * a, rgba[i + 1] as f32 * a, rgba[i + 2] as f32 * a, a]
    };
    let mut out = vec![0u8; to * to * 4];
    let scale = side as f32 / to as f32;
    for y in 0..to {
        for x in 0..to {
            let mut sum = [0f32; 4];
            let mut weight = 0f32;
            if scale > 1.0 {
                let (x0, x1) = ((x as f32 * scale) as usize, (((x + 1) as f32 * scale).ceil() as usize).min(side));
                let (y0, y1) = ((y as f32 * scale) as usize, (((y + 1) as f32 * scale).ceil() as usize).min(side));
                for sy in y0..y1.max(y0 + 1) {
                    for sx in x0..x1.max(x0 + 1) {
                        let p = at(sx, sy);
                        for k in 0..4 {
                            sum[k] += p[k];
                        }
                        weight += 1.0;
                    }
                }
            } else {
                let (fx, fy) = (((x as f32 + 0.5) * scale - 0.5).max(0.0), ((y as f32 + 0.5) * scale - 0.5).max(0.0));
                let (x0, y0) = (fx as usize, fy as usize);
                let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                for (sx, sy, w) in [
                    (x0, y0, (1.0 - tx) * (1.0 - ty)),
                    (x0 + 1, y0, tx * (1.0 - ty)),
                    (x0, y0 + 1, (1.0 - tx) * ty),
                    (x0 + 1, y0 + 1, tx * ty),
                ] {
                    let p = at(sx, sy);
                    for k in 0..4 {
                        sum[k] += p[k] * w;
                    }
                }
                weight = 1.0;
            }
            let a = sum[3] / weight;
            let o = (y * to + x) * 4;
            for k in 0..3 {
                out[o + k] = if sum[3] > 0.0 { (sum[k] / sum[3]).round().clamp(0.0, 255.0) as u8 } else { 0 };
            }
            out[o + 3] = a.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// Writes a Windows icon file holding a square picture at the sizes Windows asks for (16 to
/// 256 pixels), for the program file's icon.
pub fn write_ico(path: &Path, side: u32, rgba: &[u8]) -> std::io::Result<()> {
    if side == 0 || rgba.len() != (side * side * 4) as usize {
        return Err(std::io::Error::other("the icon picture is not square"));
    }
    let sizes = [16u32, 24, 32, 48, 64, 128, 256];
    let mut images: Vec<Vec<u8>> = Vec::new();
    for &size in &sizes {
        let pixels = resize_square(rgba, side, size);
        if size == 256 {
            // The largest size is stored as a PNG, as Windows expects.
            let mut png_bytes = Vec::new();
            {
                let mut encoder = png::Encoder::new(&mut png_bytes, size, size);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
                writer.write_image_data(&pixels).map_err(std::io::Error::other)?;
            }
            images.push(png_bytes);
            continue;
        }
        // The others as bitmaps: a header, the pixels bottom row first as BGRA, then an
        // (empty) one-bit mask.
        let mut bmp = Vec::new();
        bmp.extend(40u32.to_le_bytes());
        bmp.extend((size as i32).to_le_bytes());
        bmp.extend((size as i32 * 2).to_le_bytes());
        bmp.extend(1u16.to_le_bytes());
        bmp.extend(32u16.to_le_bytes());
        bmp.extend([0u8; 24]);
        for y in (0..size as usize).rev() {
            for x in 0..size as usize {
                let p = &pixels[(y * size as usize + x) * 4..][..4];
                bmp.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        bmp.extend(vec![0u8; (size.div_ceil(32) * 4 * size) as usize]);
        images.push(bmp);
    }
    let mut file = Vec::new();
    file.extend([0u16.to_le_bytes(), 1u16.to_le_bytes(), (sizes.len() as u16).to_le_bytes()].concat());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (size, image) in sizes.iter().zip(&images) {
        let dimension = if *size >= 256 { 0 } else { *size as u8 };
        file.extend([dimension, dimension, 0, 0]);
        file.extend(1u16.to_le_bytes());
        file.extend(32u16.to_le_bytes());
        file.extend((image.len() as u32).to_le_bytes());
        file.extend(offset.to_le_bytes());
        offset += image.len() as u32;
    }
    for image in &images {
        file.extend(image);
    }
    // A file that already holds this icon is left alone: Cargo goes by the file's time, and
    // writing it again would build the program it belongs to once more for nothing.
    if std::fs::read(path).is_ok_and(|old| old == file) {
        return Ok(());
    }
    std::fs::write(path, file)
}

/// A program's icon for Linux desktops: the picture as a PNG 256 pixels across, as their app
/// menus and docks take it.
pub fn write_icon_png(path: &Path, side: u32, rgba: &[u8]) -> std::io::Result<()> {
    if side == 0 || rgba.len() != (side * side * 4) as usize {
        return Err(std::io::Error::other("the icon picture is not square"));
    }
    write_png(path, 256, 256, &resize_square(rgba, side, 256))
}
