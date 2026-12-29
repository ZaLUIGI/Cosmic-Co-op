//! Changed copies of the game's files, kept in the player's settings folder and made again only
//! when what they are made from changes.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use sb4_assets::archive::Archive;
use sb4_assets::{be, encode};

use crate::{lettering, logo, prompt};

/// Goes up when the files come out differently from the same game.
const VERSION: u32 = 2;

const LOGO_ARCHIVE: &str = "LayoutData/TitleLogo.arc";

/// Makes every changed file for the extracted game in `disc` and returns the folder that holds
/// them, laid out as the disc's `files`. A file that cannot be made is left as the game has it.
/// The title has our logo when `show_logo`.
pub fn prepare(disc: &Path, folder: PathBuf, show_logo: bool) -> PathBuf {
    let source = disc.join("files");
    let logo = if show_logo { make_logo(&source, &folder) } else { make(&source, &folder, LOGO_ARCHIVE, "", prompt::hide_name) };
    let prompt = make(&source, &folder, "LayoutData/PressStart.arc", "", prompt::hide);
    for error in [logo, prompt].into_iter().filter_map(Result::err) {
        eprintln!("[look] {error}");
    }
    folder
}

fn make_logo(source: &Path, folder: &Path) -> Result<(), String> {
    let (name, font) = lettering::system_font().ok_or("no bold system font for the logo")?;
    make(source, folder, LOGO_ARCHIVE, &name.to_string_lossy(), |archive| {
        logo::apply(archive, font)?;
        prompt::hide_name(archive)
    })
}

fn make(
    source: &Path,
    folder: &Path,
    name: &str,
    with: &str,
    change: impl FnOnce(&mut Archive) -> Result<(), String>,
) -> Result<(), String> {
    let out = folder.join(name);
    let stamp_file = out.with_extension("stamp");
    let bytes = std::fs::read(source.join(name)).map_err(|e| format!("{name}: {e}"))?;
    let mut hasher = DefaultHasher::new();
    (VERSION, with, &bytes).hash(&mut hasher);
    let stamp = format!("{:016x}", hasher.finish());
    if out.is_file() && std::fs::read_to_string(&stamp_file).is_ok_and(|made| made == stamp) {
        return Ok(());
    }
    // A file that can no longer be made must not be served from an earlier time.
    let _ = std::fs::remove_file(&out);
    let mut archive = Archive::open(bytes).ok_or_else(|| format!("{name} is not an archive"))?;
    change(&mut archive)?;
    write(&out, &encode::yaz0_encode(archive.data())).and_then(|()| std::fs::write(&stamp_file, stamp)).map_err(|e| format!("{}: {e}", out.display()))
}

pub(crate) fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let unfinished = path.with_extension("tmp");
    std::fs::write(&unfinished, bytes)?;
    std::fs::rename(unfinished, path)
}

/// A pane's flags, name and place within its section of a layout file.
const PANE_FLAGS: usize = 0x08;
const VISIBLE: u8 = 1;
const PANE_NAME: usize = 0x0C;
const PANE_PLACE: usize = 0x24;
const PANE_SIZE: usize = 0x4C;

/// The name and the section of every pane and picture in a layout file.
pub fn layout_panes(layout: &[u8]) -> Vec<(String, usize)> {
    let mut panes = Vec::new();
    if !layout.starts_with(b"RLYT") {
        return panes;
    }
    let (Some(first), Some(count)) = (be::u16(layout, 12), be::u16(layout, 14)) else { return panes };
    let mut at = usize::from(first);
    for _ in 0..count {
        let Some(size) = be::u32(layout, at + 4).map(|size| size as usize).filter(|&size| size >= 8) else { break };
        let Some(section) = layout.get(at..at + size) else { break };
        if size >= PANE_SIZE && (section.starts_with(b"pan1") || section.starts_with(b"pic1")) {
            panes.push((be::cstr(section, PANE_NAME, 16).unwrap_or_default(), at));
        }
        at += size;
    }
    panes
}

pub fn pane_place(layout: &[u8], at: usize) -> [f32; 2] {
    [0, 4].map(|i| be::f32(layout, at + PANE_PLACE + i).unwrap_or(0.0))
}

pub fn set_pane_place(layout: &mut [u8], at: usize, place: [f32; 2]) {
    for (i, value) in place.into_iter().enumerate() {
        layout[at + PANE_PLACE + i * 4..][..4].copy_from_slice(&value.to_be_bytes());
    }
}

pub fn hide_pane(layout: &mut [u8], at: usize) {
    layout[at + PANE_FLAGS] &= !VISIBLE;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A layout holding one pane, "Pane", at (1, 2).
    fn layout() -> Vec<u8> {
        let mut layout = b"RLYT\xFE\xFF\x00\x08\x00\x00\x00\x5C\x00\x10\x00\x01".to_vec();
        layout.extend_from_slice(b"pan1\x00\x00\x00\x4C\x01\x00\x00\x00Pane");
        layout.resize(0x10 + PANE_PLACE, 0);
        layout.extend([1.0f32, 2.0].iter().flat_map(|v| v.to_be_bytes()));
        layout.resize(0x10 + PANE_SIZE, 0);
        layout
    }

    #[test]
    fn panes_are_found_and_moved() {
        let mut layout = layout();
        assert_eq!(layout_panes(&layout), [("Pane".to_string(), 0x10)]);
        assert_eq!(pane_place(&layout, 0x10), [1.0, 2.0]);
        set_pane_place(&mut layout, 0x10, [3.0, -4.0]);
        assert_eq!(pane_place(&layout, 0x10), [3.0, -4.0]);
        hide_pane(&mut layout, 0x10);
        assert_eq!(layout[0x10 + PANE_FLAGS], 0);
    }

    #[test]
    fn a_cut_off_layout_is_no_panic() {
        let layout = layout();
        assert!(layout_panes(&layout[..0x20]).is_empty());
        assert!(layout_panes(b"RLYT").is_empty());
    }
}
