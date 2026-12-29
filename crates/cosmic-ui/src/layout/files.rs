//! What layouts are read from: the game's archives, their pictures, and the fonts they share.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use sb4_assets::archive::Archive;
use sb4_assets::be;
use sb4_formats::brfnt::{self, BitmapFont};
use sb4_formats::{Image, tpl};

use super::{Animation, Layout, Painting, sections};

pub struct Font {
    pub letters: BitmapFont,
    /// The width a text's size counts against.
    pub width: f32,
}

impl Font {
    fn read(data: &[u8], name: &str) -> Option<Font> {
        const WIDTH: usize = 29;
        let info = sections(data)?.into_iter().find(|(kind, _)| kind == b"FINF")?.1;
        Some(Font { letters: brfnt::decode(data, name)?, width: f32::from(be::u8(info, WIDTH)?.max(1)) })
    }
}

/// The fonts, shared by every layout.
pub struct Shared {
    fonts: HashMap<String, Font>,
}

/// The font for letters that a text's own font lacks.
const SPARE_FONT: &str = "MessageFont26.brfnt";

/// The disc's folder of a language: its English one where it has one, else the first by name.
fn language_folder(files: &Path) -> Result<String, String> {
    let folder = files.join("LocalizeData");
    let found = std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let names = found.flatten().filter(|entry| entry.path().is_dir()).map(|entry| entry.file_name().to_string_lossy().into_owned());
    names.min_by_key(|name| (!name.ends_with("English"), name.clone())).ok_or_else(|| format!("{} is empty", folder.display()))
}

impl Shared {
    /// `files` is the disc's `files` folder.
    pub fn load(files: &Path) -> Result<Shared, String> {
        let archive = open(&files.join("LocalizeData").join(language_folder(files)?).join("LayoutData/Font.arc"))?;
        let fonts: HashMap<_, _> = archive
            .with_extension("brfnt")
            .filter_map(|file| Some((file.name().to_string(), Font::read(archive.bytes(file), file.name())?)))
            .collect();
        if fonts.contains_key(SPARE_FONT) { Ok(Shared { fonts }) } else { Err(format!("Font.arc has no {SPARE_FONT}")) }
    }

    pub fn font(&self, name: Option<&String>) -> &Font {
        name.and_then(|name| self.fonts.get(name)).unwrap_or_else(|| self.spare())
    }

    pub fn spare(&self) -> &Font {
        &self.fonts[SPARE_FONT]
    }
}

pub type Pictures = HashMap<String, Image>;

fn open(path: &Path) -> Result<Archive, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Archive::open(bytes).ok_or_else(|| format!("{} is not an archive", path.display()))
}

/// A layout on the screen, with its pictures and animations.
#[derive(Clone)]
pub struct Instance {
    pub layout: Layout,
    pub pictures: Arc<Pictures>,
    animations: Arc<HashMap<String, Animation>>,
    /// The sizes the layout gives its texts, before they are made to fit.
    text_sizes: HashMap<String, [f32; 2]>,
}

/// A pane for another language ends in one of these.
const OTHER_LANGUAGES: [&str; 13] = ["JpJa", "UsSp", "UsFr", "EuEn", "EuSp", "EuFr", "EuGe", "EuIt", "EuDu", "KrKo", "CnSi", "CnTr", "AsTr"];

impl Instance {
    /// Loads `LayoutData/<name>.arc`.
    pub fn load(files: &Path, name: &str) -> Result<Instance, String> {
        let archive = open(&files.join(format!("LayoutData/{name}.arc")))?;
        let layout = archive.find_suffix(&format!("{name}.brlyt")).and_then(|file| Layout::read(archive.bytes(file)));
        let mut layout = layout.ok_or_else(|| format!("{name}.arc has no layout that can be read"))?;
        for pane in &mut layout.panes {
            if OTHER_LANGUAGES.iter().any(|language| pane.name.len() > language.len() && pane.name.ends_with(language)) {
                pane.visible = false;
            }
        }
        let pictures = archive.with_extension("tpl").filter_map(|file| {
            let image = tpl::decode(archive.bytes(file), file.name()).into_iter().next()?;
            Some((file.name().to_string(), image))
        });
        let animations = archive.with_extension("brlan").filter_map(|file| {
            let name = file.name().strip_suffix(".brlan")?;
            Some((name.to_string(), Animation::read(archive.bytes(file))?))
        });
        Ok(Instance { layout, pictures: Arc::new(pictures.collect()), animations: Arc::new(animations.collect()), text_sizes: HashMap::new() })
    }

    /// Puts an animation at a frame: round again where it loops, else held at its end.
    pub fn play(&mut self, name: &str, frame: f32) {
        let Some(animation) = self.animations.get(name) else { return };
        let frames = f32::from(animation.frames);
        let frame = if animation.loops && frames > 0.0 { frame % frames } else { frame };
        animation.apply(&mut self.layout, frame.clamp(0.0, (frames - 1.0).max(0.0)));
    }

    /// How many frames an animation has, none where there is no such animation.
    pub fn frames(&self, name: &str) -> f32 {
        self.animations.get(name).map_or(0.0, |animation| animation.frames.into())
    }

    /// Writes into a text pane at `grow` times its own size, or as large as fits across.
    pub fn set_text(&mut self, shared: &Shared, name: &str, text: &str, grow: f32) {
        const ROOM: f32 = 0.96;
        let Layout { fonts, panes, .. } = &mut self.layout;
        let Some(pane) = panes.iter_mut().find(|pane| pane.name == name) else { return };
        let width = pane.size[0];
        let Some(shown) = pane.text_mut() else { return };
        let size = *self.text_sizes.entry(name.to_string()).or_insert(shown.size);
        shown.text = text.to_string();
        shown.size = size.map(|v| v * grow);
        let needed = Painting::text_width(shared, fonts.get(shown.font), shown, text);
        if needed > width * ROOM {
            shown.size = shown.size.map(|v| v * width * ROOM / needed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::language_folder;

    #[test]
    fn the_font_is_looked_for_in_the_languages_a_disc_has() {
        let dir = std::env::temp_dir().join(format!("sb4-cosmic-ui-languages-{}", std::process::id()));
        assert!(language_folder(&dir).is_err());
        for (disc, folders, found) in [
            ("europe", &["EuEnglish", "EuFrench", "EuGerman"][..], "EuEnglish"),
            ("america", &["UsFrench", "UsEnglish"], "UsEnglish"),
            ("japan", &["JpJapanese"], "JpJapanese"),
        ] {
            for folder in folders {
                std::fs::create_dir_all(dir.join(disc).join("LocalizeData").join(folder)).unwrap();
            }
            assert_eq!(language_folder(&dir.join(disc)).as_deref(), Ok(found), "{disc}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
