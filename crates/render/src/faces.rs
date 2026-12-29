//! The characters' faces, from the game's own pictures: on the name tags, in the player list, on
//! the World Map, on the scoreboards and on the loading screen.

use std::collections::HashMap;
use std::path::Path;

use egui::{ColorImage, TextureHandle, TextureOptions};
use sb4_cosmic_ui::character_icon::{Icon, Icons};
use sb4_settings::{Character, Portrait, ToadColour, YoshiColour};

use crate::overlay::art::picture;

const STAR_BIT_BANK: &str = "LayoutData/StarPieceBank.arc";
const MARGIN: usize = 2;

/// The faces as they were painted, to be handed to the graphics card.
pub(crate) struct Painted(Vec<(Portrait, ColorImage)>);

impl Painted {
    /// `files` is the game's `files` folder.
    pub fn read(files: &Path) -> Painted {
        let icons = Icons::read(files);
        let [mario, luigi] = ["MyBankIconMario.tpl", "MyBankIconLuigi.tpl"].map(|name| bank_icon(files, name));
        let paint = |face: Portrait| {
            let brother = if face.character.is_luigi_underneath() { luigi.as_ref() } else { mario.as_ref() }?;
            let own = icons.paint(face, brother, MARGIN);
            let icon = own.as_ref().unwrap_or(brother);
            Some((face, ColorImage::from_rgba_unmultiplied([icon.w, icon.h], &icon.px.concat())))
        };
        let toads = ToadColour::ALL.map(|toad| Portrait { toad, ..Character::Toad.into() });
        let yoshis = YoshiColour::ALL.map(|yoshi| Portrait { yoshi, ..Character::Yoshi.into() });
        let others = Character::OFFERED.into_iter().filter(|c| ![Character::Toad, Character::Yoshi].contains(c)).map(Portrait::from);
        Painted(others.chain(toads).chain(yoshis).filter_map(paint).collect())
    }
}

#[derive(Default)]
pub(crate) struct Faces(HashMap<Portrait, TextureHandle>);

impl Faces {
    /// `files` is the game's `files` folder.
    pub fn load(ctx: &egui::Context, files: &Path) -> Faces {
        Faces::new(ctx, Painted::read(files))
    }

    pub fn new(ctx: &egui::Context, painted: Painted) -> Faces {
        let texture = |(face, pixels): (Portrait, ColorImage)| (face, ctx.load_texture(face.character.label(), pixels, TextureOptions::LINEAR));
        Faces(painted.0.into_iter().map(texture).collect())
    }

    /// The face, or Mario's for one there is none of.
    pub fn of(&self, face: Portrait) -> Option<&TextureHandle> {
        self.0.get(&face.plain()).or_else(|| self.0.get(&Portrait::default()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn bank_icon(files: &Path, name: &str) -> Option<Icon> {
    let image = picture(files, STAR_BIT_BANK, name)?;
    let px = image.rgba.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
    Some(Icon { w: image.width as usize, h: image.height as usize, px })
}
