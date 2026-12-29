//! The macOS icon file (`.icns`): a picture at the sizes an app icon is shown at, each stored as
//! a PNG, for the app bundle's `AppIcon.icns`.

use std::path::Path;

/// The entries of the file, as (type, pixels across): 128 to 1024 pixels, and the same
/// pictures again as the doubled sizes of a screen with twice the pixels (`ic11` and `ic12` hold
/// the doubled 16 and 32 points).
const ENTRIES: [(&[u8; 4], u32); 8] = [
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic13", 256),
    (b"ic08", 256),
    (b"ic14", 512),
    (b"ic09", 512),
    (b"ic10", 1024),
];

/// The bytes of an `.icns` file holding a square picture, `rgba` (`side` pixels across).
pub fn icns_bytes(side: u32, rgba: &[u8]) -> std::io::Result<Vec<u8>> {
    if side == 0 || rgba.len() != (side as usize) * (side as usize) * 4 {
        return Err(std::io::Error::other("the icon picture is not square"));
    }
    let mut body = Vec::new();
    for (kind, size) in ENTRIES {
        let pixels = sb4_look::util::resize_square(rgba, side, size);
        let mut png_bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut png_bytes, size, size);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().and_then(|mut writer| writer.write_image_data(&pixels)).map_err(std::io::Error::other)?;
        body.extend(kind);
        body.extend((png_bytes.len() as u32 + 8).to_be_bytes());
        body.extend(png_bytes);
    }
    let mut file = Vec::from(*b"icns");
    file.extend((body.len() as u32 + 8).to_be_bytes());
    file.extend(body);
    Ok(file)
}

/// Writes an icon file holding a square picture, for the app bundle. A file that already holds
/// this icon is left alone.
pub fn write_icns(path: &Path, side: u32, rgba: &[u8]) -> std::io::Result<()> {
    let file = icns_bytes(side, rgba)?;
    if std::fs::read(path).is_ok_and(|old| old == file) {
        return Ok(());
    }
    std::fs::write(path, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entries of an icns file as (type, picture's width), read back as a reader would.
    fn entries(file: &[u8]) -> Vec<(String, u32)> {
        assert_eq!(&file[..4], b"icns");
        assert_eq!(u32::from_be_bytes(file[4..8].try_into().unwrap()) as usize, file.len(), "the header's length is the file's");
        let mut found = Vec::new();
        let mut at = 8;
        while at < file.len() {
            let length = u32::from_be_bytes(file[at + 4..at + 8].try_into().unwrap()) as usize;
            let png = &file[at + 8..at + length];
            let decoder = png::Decoder::new(png);
            let reader = decoder.read_info().unwrap();
            let info = reader.info();
            assert_eq!(info.width, info.height);
            found.push((String::from_utf8(file[at..at + 4].to_vec()).unwrap(), info.width));
            at += length;
        }
        assert_eq!(at, file.len());
        found
    }

    #[test]
    fn the_file_holds_every_size_as_a_png_under_its_own_type() {
        let picture: Vec<u8> = (0..48 * 48).flat_map(|i| [(i % 48) as u8 * 5, 40, 200, 255]).collect();
        let file = icns_bytes(48, &picture).unwrap();
        let found = entries(&file);
        let want: Vec<(String, u32)> = ENTRIES.iter().map(|(kind, size)| (String::from_utf8(kind.to_vec()).unwrap(), *size)).collect();
        assert_eq!(found, want);
        assert!(found.iter().any(|(kind, size)| kind == "ic10" && *size == 1024));
    }

    #[test]
    fn a_picture_that_is_not_square_is_refused() {
        assert!(icns_bytes(2, &[0; 12]).is_err());
        assert!(icns_bytes(0, &[]).is_err());
    }

    #[test]
    fn transparent_edges_keep_their_colour_and_a_flat_picture_stays_flat() {
        // One opaque red pixel beside a clear one: the clear one's colour must not tint the edge.
        let picture = [255, 0, 0, 255, 0, 255, 0, 0, 255, 0, 0, 255, 0, 255, 0, 0];
        let big = sb4_look::util::resize_square(&picture, 2, 8);
        assert!(big.chunks_exact(4).all(|p| p[3] == 0 || (p[0] == 255 && p[1] == 0)), "no green in what is seen");
        let flat: Vec<u8> = [10, 20, 30, 255].repeat(64 * 64);
        assert!(sb4_look::util::resize_square(&flat, 64, 16).chunks_exact(4).all(|p| p == [10, 20, 30, 255]));
    }

    #[test]
    fn the_same_icon_is_not_written_twice() {
        let dir = std::env::temp_dir().join(format!("sb4-icns-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("AppIcon.icns");
        let picture = [200u8, 100, 50, 255].repeat(16 * 16);
        write_icns(&path, 16, &picture).unwrap();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        write_icns(&path, 16, &picture).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
