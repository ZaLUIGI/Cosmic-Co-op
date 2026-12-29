//! Readers for the game's own file formats, so the launcher and the game can show the fonts, textures and
//! sounds that are already in the player's copy of the game. Nothing here is specific to one
//! file: each module reads one container or encoding and returns plain pixels or samples.
//!
//! Every reader is bounds-checked and returns `None` on data it does not understand; none of them
//! panics on a malformed file.
#![forbid(unsafe_code)]

pub use sb4_assets::archive;
pub mod ast;
pub mod baa;
pub mod bcsv;
pub mod brfnt;
pub mod brlyt;
pub mod bti;
#[cfg(any(test, feature = "test-support"))]
pub mod encode;
pub mod gxtex;
pub mod hd;
pub mod jaudio;
pub mod msbt;
pub mod tpl;
pub use sb4_assets::yaz0;

/// Big-endian reads that return `None` past the end of the data.
pub(crate) use sb4_assets::be;

/// A decoded picture: 8-bit RGBA, not premultiplied, rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The GX texture format the picture was stored in.
    pub format: u32,
    /// The HD texture pack's sharper copy, drawn in its place at the same size on screen.
    pub hd: Option<Box<Image>>,
}

impl Image {
    /// The HD pack's copy of a texture stored as `pixels`, as an image to attach to it.
    pub fn hd_copy(format: u32, width: u32, height: u32, pixels: &[u8]) -> Option<Box<Image>> {
        let (width, height, rgba) = hd::copy_of(format, width, height, pixels)?;
        Some(Box::new(Image { name: String::new(), width, height, rgba, format, hd: None }))
    }

    /// The picture to upload for drawing: the HD copy when there is one.
    pub fn sharpest(&self) -> &Image {
        self.hd.as_deref().unwrap_or(self)
    }

    pub fn pixel_count(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    /// Mean alpha, 0.0 to 1.0. Used to tell opaque backdrops from sprites.
    pub fn coverage(&self) -> f32 {
        if self.rgba.is_empty() {
            return 0.0;
        }
        let sum: u64 = self.rgba.chunks_exact(4).map(|p| p[3] as u64).sum();
        sum as f32 / (255.0 * (self.rgba.len() / 4) as f32)
    }
}
