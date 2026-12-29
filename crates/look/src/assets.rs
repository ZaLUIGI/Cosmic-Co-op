//! Picks the launcher's look out of the player's game files: which fonts draw the text, which
//! textures make the backdrop and logo, and which sampled sounds play on hover and click.
//!
//! Nothing is copied or cached: the files are read from the extracted game folder each time the
//! launcher starts, and decoded in memory.
//!
//! Every choice can be overridden in `launcher-theme.toml` next to `settings.toml`, using the
//! references `sb4-launcher --list-assets <folder>` prints:
//!
//! ```toml
//! body_font = "LayoutData/Font.arc:messagefont26.brfnt"
//! title_font = "LayoutData/Font.arc:menufont64.brfnt"
//! logo = "LocalizeData/UsEnglish/LayoutData/TitleLogo.arc:timg/Logo.tpl#0"
//! backdrop = ["ObjectData/GalaxySky.arc:GalaxySky.bdl#0"]
//! music = "AudioRes/Stream/SMG2_title_strm.ast"
//!
//! [sounds]
//! hover = "SE_SY_CURSOR_1"      # a sound effect, by the game's own name for it
//! select = "SE_SY_DECIDE_1"
//! back = "SE_SY_CANCEL_1"
//! play = "B64kawa_20.aw#18"     # or one raw wave: file name and index
//! open = "SE_SY_PAUSE_ON"       # a menu popping up over the game
//! ```

use crate::formats::archive::Archive;
use crate::formats::baa::SoundBank;
use crate::formats::brfnt::{self, BitmapFont};
use crate::formats::jaudio::{self, WaveGroup, WaveInfo};
use crate::formats::{Image, brlyt, bti, gxtex, tpl, yaz0};
use crate::gamefiles::GameDir;
use serde::Deserialize;
use std::path::Path;
use std::sync::Arc;

/// File name of the optional override file, next to `settings.toml`.
pub const THEME_FILE_NAME: &str = "launcher-theme.toml";

/// Manual choices that replace the automatic ones.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ThemeOverrides {
    pub body_font: Option<String>,
    pub title_font: Option<String>,
    pub logo: Option<String>,
    pub backdrop: Option<Vec<String>>,
    /// A music stream, as its path under `files/`.
    pub music: Option<String>,
    pub sounds: SoundOverrides,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct SoundOverrides {
    pub hover: Option<String>,
    pub select: Option<String>,
    pub back: Option<String>,
    pub play: Option<String>,
    pub open: Option<String>,
}

impl ThemeOverrides {
    /// Reads the override file; a missing or invalid file means no overrides.
    pub fn load(path: &Path) -> ThemeOverrides {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }
}

/// A decoded one-shot sound: mono samples in -1.0..1.0.
#[derive(Clone, Debug)]
pub struct Sound {
    pub samples: Arc<[f32]>,
    pub rate: f32,
    /// Where it came from, as an asset reference.
    pub source: String,
}

/// The game's music for the launcher: interleaved stereo samples and where they loop.
#[derive(Clone, Debug)]
pub struct Music {
    pub samples: Arc<Vec<i16>>,
    pub rate: u32,
    /// Frame the music returns to when it reaches `loop_end`.
    pub loop_start: usize,
    pub loop_end: usize,
    /// The stream it came from, as its path under `files/`.
    pub source: String,
}

impl Music {
    pub fn seconds(&self) -> f32 {
        self.samples.len() as f32 / 2.0 / self.rate.max(1) as f32
    }
}

#[derive(Clone, Debug, Default)]
pub struct SoundSet {
    pub hover: Option<Sound>,
    pub select: Option<Sound>,
    pub back: Option<Sound>,
    pub play: Option<Sound>,
    /// A menu popping up over the game: the game's own sound for its pause menu appearing.
    pub open: Option<Sound>,
}

impl SoundSet {
    pub fn count(&self) -> usize {
        [&self.hover, &self.select, &self.back, &self.play, &self.open]
            .iter()
            .filter(|s| s.is_some())
            .count()
    }
}

/// One picture of the title logo, placed as the game's layout places it.
#[derive(Clone, Debug)]
pub struct LogoPiece {
    pub image: Image,
    /// The layout pane it came from.
    pub pane: String,
    /// Centre and size in layout units; x to the right, y down.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub tint: [u8; 3],
    pub alpha: f32,
    /// A soft light drawn by adding to what is behind it, rather than covering it.
    pub glow: bool,
}

/// The title logo: its pictures back to front, and the box around the solid ones.
#[derive(Clone, Debug)]
pub struct Logo {
    pub pieces: Vec<LogoPiece>,
    /// Left, top, right, bottom of the solid pictures, in layout units.
    pub bounds: [f32; 4],
}

/// How a backdrop picture covers the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerKind {
    /// Repeated in both directions; one tile is this fraction of the window's height tall.
    Tile { tile_height: f32 },
    /// One row repeated sideways, between these fractions of the window's height.
    Band { top: f32, bottom: f32 },
}

#[derive(Clone, Debug)]
pub struct BackdropLayer {
    pub image: Image,
    pub kind: LayerKind,
    pub tint: [u8; 3],
    pub opacity: f32,
    /// Added to what is behind it as light.
    pub additive: bool,
    /// Sideways drift, in tiles per second.
    pub drift: f32,
}

/// Pieces of the game's own interface, used to draw the launcher's controls.
#[derive(Clone, Debug, Default)]
pub struct Kit {
    /// The rounded corner the game builds its buttons from.
    pub button: Option<Image>,
    /// The corner of the game's message window frame.
    pub panel: Option<Image>,
    /// The pointing hand and its shadow, and the closed hand and its own shadow.
    pub pointer: Option<Image>,
    pub pointer_shadow: Option<Image>,
    pub pointer_grip: Option<Image>,
    pub pointer_grip_shadow: Option<Image>,
    pub back_arrow: Option<Image>,
    /// The small solid white texture the game stretches for its own flat fills and fades.
    pub filler: Option<Image>,
    /// The star of the game's pointer.
    pub star: Option<Image>,
    /// The corner of the galaxy information window: a thick line with a dark edge, drawn in
    /// orange for the launcher's frames.
    pub frame: Option<Image>,
    /// The arrow the game points at the chosen file with (pointing left).
    pub arrow: Option<Image>,
    /// A tick and a cross from the game's guidance screens.
    pub check: Option<Image>,
    pub cross: Option<Image>,
    /// The power star from the star counter, in colour.
    pub power_star: Option<Image>,
    /// The game's picture of the player's ship, from its credits: the launcher's own mark.
    pub ship: Option<Image>,
    /// Portraits: Mario, and the yellow Luma that follows the menu cursor.
    pub portrait: Option<Image>,
    pub luma: Option<Image>,
    /// The red Luma from the title logo, for the window's title strip.
    pub title_luma: Option<Image>,
    /// The HOME Menu's minus sign and the world map's square frame, for the window buttons.
    pub minus: Option<Image>,
    pub square: Option<Image>,
    /// The galaxy name plate's corner and its outline, for the boxes that hold text.
    pub plate: Option<Image>,
    pub plate_outline: Option<Image>,
    /// The talk balloon's corner and its outline, for messages.
    pub balloon: Option<Image>,
    pub balloon_outline: Option<Image>,
    /// The dot the galaxy information window repeats for its dotted rule.
    pub dot: Option<Image>,
    /// The Star Bit bank's up arrow, for lists that scroll.
    pub up_down: Option<Image>,
}

impl Kit {
    pub fn pieces(&self) -> [&Option<Image>; 26] {
        [
            &self.ship,
            &self.square,
            &self.button,
            &self.panel,
            &self.pointer,
            &self.pointer_shadow,
            &self.pointer_grip,
            &self.pointer_grip_shadow,
            &self.back_arrow,
            &self.filler,
            &self.star,
            &self.frame,
            &self.arrow,
            &self.check,
            &self.cross,
            &self.power_star,
            &self.portrait,
            &self.luma,
            &self.title_luma,
            &self.minus,
            &self.plate,
            &self.plate_outline,
            &self.balloon,
            &self.balloon_outline,
            &self.dot,
            &self.up_down,
        ]
    }

    pub fn count(&self) -> usize {
        self.pieces().iter().filter(|p| p.is_some()).count()
    }
}

/// Everything the launcher shows or plays that comes from the game files.
#[derive(Debug, Default)]
pub struct ThemeAssets {
    pub body_font: Option<BitmapFont>,
    pub title_font: Option<BitmapFont>,
    /// The game's font of button and item pictures (A and B buttons, stars, coins).
    pub icon_font: Option<BitmapFont>,
    pub logo: Option<Logo>,
    /// Backdrop layers, back to front.
    pub backdrop: Vec<BackdropLayer>,
    /// The sky of each world on the game's world maps, World 1 first (World S last).
    pub worlds: Vec<Image>,
    pub kit: Kit,
    pub sounds: SoundSet,
    /// The music to start with: the one asked for, or the game's title-screen music.
    pub music: Option<Music>,
    /// Every recorded track in the game, named in its own words.
    pub tracks: Vec<crate::jukebox::Track>,
    /// The game's name as the game itself writes it.
    pub game_title: Option<String>,
    /// What was found and what was not, one line each, for the game-files page.
    pub notes: Vec<String>,
}

impl ThemeAssets {
    /// The launcher draws nothing of its own, so it can only open when the game files gave it
    /// at least a font for its text and the button piece its controls are built from.
    pub fn usable(&self) -> bool {
        self.body_font.is_some() && self.kit.button.is_some()
    }

    /// A square picture for the window's icon: the squarest solid picture of the logo that is
    /// at least 16 pixels across (the title's little star friend, in this game). RGBA pixels
    /// and the side length.
    pub fn icon(&self) -> Option<(Vec<u8>, u32)> {
        // The game's own picture of the player's ship, when it has one.
        if let Some(ship) = &self.kit.ship
            && ship.width == ship.height
            && ship.width >= 16
        {
            return Some((ship.rgba.clone(), ship.width));
        }
        let logo = self.logo.as_ref()?;
        let piece = logo
            .pieces
            .iter()
            .filter(|p| !p.glow && p.image.width >= 16 && p.image.height >= 16)
            .min_by(|a, b| {
                let squareness = |i: &Image| {
                    let (w, h) = (i.width as f32, i.height as f32);
                    (w.max(h) / w.min(h), -(w * h))
                };
                squareness(&a.image)
                    .partial_cmp(&squareness(&b.image))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })?;
        let image = &piece.image;
        let side = image.width.max(image.height);
        // Centre the picture on a transparent square.
        let mut rgba = vec![0u8; (side * side * 4) as usize];
        let (dx, dy) = ((side - image.width) / 2, (side - image.height) / 2);
        for y in 0..image.height {
            let from = (y * image.width * 4) as usize;
            let to = (((y + dy) * side + dx) * 4) as usize;
            let len = (image.width * 4) as usize;
            rgba[to..to + len].copy_from_slice(image.rgba.get(from..from + len)?);
        }
        Some((rgba, side))
    }
}

// ---------------------------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------------------------

/// Largest file opened while searching, so a stray video or stream is never read whole.
const MAX_ARCHIVE_BYTES: u64 = 48 << 20;

/// Language folders under `LocalizeData`, most preferred first. Others follow in name order.
const PREFERRED_LANGUAGES: [&str; 3] = ["UsEnglish", "EuEnglish", "English"];

pub fn open_archive(game: &GameDir, rel: &str) -> Option<Archive> {
    if game.file_size(rel)? > MAX_ARCHIVE_BYTES {
        return None;
    }
    Archive::open(game.read(rel)?)
}

fn is_archive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".arc") || lower.ends_with(".szs")
}

/// The language folders under `LocalizeData`, most preferred first.
pub fn languages(game: &GameDir) -> Vec<String> {
    let mut languages = game.folders_in("LocalizeData");
    languages.sort_by_key(|lang| {
        PREFERRED_LANGUAGES
            .iter()
            .position(|p| p.eq_ignore_ascii_case(lang))
            .unwrap_or(usize::MAX)
    });
    languages
}

/// Folders that hold 2D layout archives, localized ones first.
fn layout_folders(game: &GameDir) -> Vec<String> {
    let mut out: Vec<String> = languages(game)
        .iter()
        .map(|lang| format!("LocalizeData/{lang}/LayoutData"))
        .collect();
    out.push("LayoutData".into());
    out.push("Font".into());
    out
}

/// A font inside the game files.
#[derive(Clone, Debug)]
pub struct FontEntry {
    pub reference: String,
    pub font: BitmapFont,
}

/// Finds every font. Archives with "font" in their name are tried first; if they hold any, the
/// rest of the layout archives are not opened.
pub fn find_fonts(game: &GameDir) -> Vec<FontEntry> {
    let mut out = Vec::new();
    let folders = layout_folders(game);
    for pass in 0..2 {
        for folder in &folders {
            for name in game.files_in(folder) {
                let lower = name.to_ascii_lowercase();
                let named_font = lower.contains("font");
                if (pass == 0) != named_font {
                    continue;
                }
                let rel = format!("{folder}/{name}");
                if lower.ends_with(".brfnt") {
                    if let Some(font) = game.read(&rel).and_then(|d| brfnt::decode(&d, &name)) {
                        out.push(FontEntry {
                            reference: rel,
                            font,
                        });
                    }
                } else if is_archive_name(&name) {
                    let Some(archive) = open_archive(game, &rel) else {
                        continue;
                    };
                    for file in archive.with_extension("brfnt") {
                        if let Some(font) = brfnt::decode(archive.bytes(file), file.name()) {
                            out.push(FontEntry {
                                reference: format!("{rel}:{}", file.path),
                                font,
                            });
                        }
                    }
                }
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    if out.is_empty() {
        // Not in the usual folders: look through the whole tree for anything named like a font.
        for rel in matching_files(game, "font") {
            let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
            if name.to_ascii_lowercase().ends_with(".brfnt") {
                if let Some(font) = game.read(&rel).and_then(|d| brfnt::decode(&d, &name)) {
                    out.push(FontEntry {
                        reference: rel,
                        font,
                    });
                }
            } else if is_archive_name(&name) {
                let Some(archive) = open_archive(game, &rel) else {
                    continue;
                };
                for file in archive.with_extension("brfnt") {
                    if let Some(font) = brfnt::decode(archive.bytes(file), file.name()) {
                        out.push(FontEntry {
                            reference: format!("{rel}:{}", file.path),
                            font,
                        });
                    }
                }
            }
        }
    }
    out
}

/// Symbols a font is checked for when the assets are listed.
const SYMBOL_CANDIDATES: &str = "▼▲◀▶▽△◁▷←→↑↓★☆●○◎■□◆◇×+-<>^~*♪…:;!?()[]/%&#@=_'\"";

/// Text every usable font must be able to draw.
const REQUIRED_TEXT: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 .,:-";

fn font_score(entry: &FontEntry, title: bool) -> i32 {
    if !entry.font.covers(REQUIRED_TEXT) {
        return i32::MIN;
    }
    let name = entry.font.name.to_ascii_lowercase();
    let mut score = 0;
    let wanted: &[(&str, i32)] = if title {
        &[
            ("menu", 100),
            ("title", 90),
            ("message", 40),
            ("cinema", 30),
        ]
    } else {
        &[("message", 100), ("menu", 60), ("cinema", 40)]
    };
    for (word, points) in wanted {
        if name.contains(word) {
            score += points;
        }
    }
    for word in ["number", "picture", "icon", "symbol"] {
        if name.contains(word) {
            score -= 200;
        }
    }
    // Body text wants a cell near 28 px; titles want the biggest cell there is.
    let cell = entry.font.cell_height as i32;
    score += if title {
        cell.min(96) / 2
    } else {
        20 - (cell - 28).abs().min(20)
    };
    if PREFERRED_LANGUAGES
        .iter()
        .any(|lang| entry.reference.contains(lang))
    {
        score += 5;
    }
    score
}

fn pick_font(fonts: &[FontEntry], title: bool) -> Option<&FontEntry> {
    fonts
        .iter()
        .map(|f| (font_score(f, title), f))
        .filter(|(score, _)| *score > i32::MIN)
        .max_by_key(|(score, _)| *score)
        .map(|(_, f)| f)
}

/// Every picture in one file of an archive, whatever its type.
fn decode_pictures(bytes: &[u8], name: &str) -> Vec<Image> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tpl") {
        tpl::decode(bytes, name)
    } else if lower.ends_with(".bti") {
        bti::decode(bytes, name).into_iter().collect()
    } else if lower.ends_with(".bdl") || lower.ends_with(".bmd") {
        bti::decode_model_textures(bytes, name)
    } else {
        Vec::new()
    }
}

/// Every picture in an archive, each with its asset reference.
pub fn archive_pictures(rel: &str, archive: &Archive) -> Vec<(String, Image)> {
    let mut out = Vec::new();
    for file in &archive.files {
        for (i, image) in decode_pictures(archive.bytes(file), file.name())
            .into_iter()
            .enumerate()
        {
            out.push((format!("{rel}:{}#{i}", file.path), image));
        }
    }
    out
}

/// True for texture formats that carry colour, as opposed to a single brightness channel.
fn is_colour(format: u32) -> bool {
    matches!(
        format,
        gxtex::RGB565
            | gxtex::RGB5A3
            | gxtex::RGBA8
            | gxtex::CI4
            | gxtex::CI8
            | gxtex::CI14X2
            | gxtex::CMPR
    )
}

/// Turns a single-channel picture into white with that channel as opacity, so it can be tinted
/// any colour. Other pictures are returned unchanged.
fn as_mask(mut image: Image) -> Image {
    if matches!(image.format, gxtex::I4 | gxtex::I8) {
        let hd = image.hd.as_mut().map(|hd| hd.rgba.chunks_exact_mut(4)).into_iter().flatten();
        for px in image.rgba.chunks_exact_mut(4).chain(hd) {
            px[0] = 255;
            px[1] = 255;
            px[2] = 255;
        }
    }
    image
}

/// The first reference that resolves to a picture.
/// The game's picture of the player's ship, for the program file's icon.
pub fn ship_picture(game: &GameDir) -> Option<Image> {
    first_image(game, &KIT_SHIP)
}

fn first_image(game: &GameDir, references: &[&str]) -> Option<Image> {
    references
        .iter()
        .find_map(|r| load_image(game, r))
        .map(as_mask)
}

/// Where the game keeps the interface pieces the launcher borrows, best first.
const KIT_BUTTON: [&str; 3] = [
    "LayoutData/SelectButton.arc:timg/MyButtonBTypeSide.tpl",
    "LayoutData/SysInfoWindow.arc:timg/MyButtonATypeSide.tpl",
    "LayoutData/PauseMenu.arc:timg/MyButtonATypeSide.tpl",
];
const KIT_PANEL: [&str; 2] = [
    "LayoutData/SysInfoWindow.arc:timg/MySysInfoWindow.tpl",
    "LayoutData/PauseMenu.arc:timg/MyPauseWindow.tpl",
];
const KIT_POINTER: [&str; 1] = ["LayoutData/DPDPointer.arc:timg/HandPointerPoint.tpl"];
const KIT_POINTER_SHADOW: [&str; 1] = ["LayoutData/DPDPointer.arc:timg/HandPointerPointShadow.tpl"];
const KIT_POINTER_GRIP: [&str; 1] = ["LayoutData/DPDPointer.arc:timg/HandPointerGrip.tpl"];
const KIT_POINTER_GRIP_SHADOW: [&str; 1] =
    ["LayoutData/DPDPointer.arc:timg/HandPointerGripShadow.tpl"];
const KIT_BACK_ARROW: [&str; 1] = ["LayoutData/BackButton.arc:timg/MyBackArrow.tpl"];
const KIT_FILLER: [&str; 4] = [
    "LayoutData/TitleLogo.arc:timg/MyBase.tpl",
    "LayoutData/SysInfoWindow.arc:timg/MyBase.tpl",
    "LayoutData/PauseMenu.arc:timg/ImBase.tpl",
    "LayoutData/InformationWindow.arc:timg/Base.tpl",
];
const KIT_STAR: [&str; 1] = ["LayoutData/DPDPointer.arc:timg/HandPointerStarP.tpl"];
const KIT_FRAME: [&str; 1] = ["LayoutData/GalaxyInfo.arc:timg/MyWindowInfo.tpl"];
const KIT_ARROW: [&str; 3] = [
    "LayoutData/MiiSelect.arc:timg/MyMiiSelArrow.tpl",
    "LayoutData/P2Manual.arc:timg/MyMiiSelArrow.tpl",
    "LayoutData/PostLetter.arc:timg/MyMiiSelArrow.tpl",
];
const KIT_CHECK: [&str; 2] = [
    "LayoutData/TiltGuidance.arc:timg/ImCheck.tpl",
    "LayoutData/BallGuidance.arc:timg/ImCheck.tpl",
];
const KIT_CROSS: [&str; 2] = [
    "LayoutData/TiltGuidance.arc:timg/ImBatsu.tpl",
    "LayoutData/BallGuidance.arc:timg/ImBatsu.tpl",
];
const KIT_POWER_STAR: [&str; 1] = ["LayoutData/StarCounter.arc:timg/ImIconStar.tpl"];
const KIT_SHIP: [&str; 1] =
    ["ObjectData/StaffRollDecorateFaceShip.arc:StaffRollDecorateFaceShip.bdl#1"];
const KIT_PORTRAIT: [&str; 1] = ["LayoutData/MiiIcon.arc:timg/MyMiiMario.tpl"];
const KIT_LUMA: [&str; 1] = ["LayoutData/MiiIcon.arc:timg/MyMiiTico.tpl"];
const KIT_TITLE_LUMA: [&str; 2] = [
    "LayoutData/TitleLogo.arc:timg/MyTitleLogoTico.tpl",
    "LayoutData/StaffRollTitle.arc:timg/MyStaffRollTitleLogoTico.tpl",
];
/// Inside each language's HOME Menu archive.
const KIT_MINUS: (&str, &str) = ("HomeButton.arc", "timg/th_mnsIcon_a.tpl");
const KIT_SQUARE: [&str; 1] = ["LayoutData/MapGalaxyWorld.arc:timg/MyMapFrame.tpl"];
const KIT_PLATE: [&str; 1] = ["LayoutData/GalaxyNamePlate.arc:timg/MyFileNamePlate.tpl"];
const KIT_PLATE_OUTLINE: [&str; 1] =
    ["LayoutData/GalaxyNamePlate.arc:timg/MyFileNamePlateOutLine.tpl"];
const KIT_BALLOON: [&str; 2] = [
    "LayoutData/TalkBalloonStretch.arc:timg/MyBalloonStretch.tpl",
    "LayoutData/TalkBalloonLetter.arc:timg/MyBalloonStretch.tpl",
];
const KIT_BALLOON_OUTLINE: [&str; 2] = [
    "LayoutData/TalkBalloonStretch.arc:timg/MyBalloonStretchOutLine.tpl",
    "LayoutData/TalkBalloonLetter.arc:timg/MyBalloonStretchOutLine.tpl",
];
const KIT_DOT: [&str; 2] = [
    "LayoutData/GalaxyInfo.arc:timg/MyDotLine.tpl",
    "LayoutData/FileInfo.arc:timg/MyDotLine.tpl",
];
const KIT_UP_DOWN: [&str; 1] = ["LayoutData/StarPieceBank.arc:timg/MyUpDownArrow.tpl"];
/// The world map skies, one per world.
const WORLD_SKIES: &str = "LayoutData/ResultMapBG.arc";
const WORLD_SKY_COUNT: usize = 7;

/// Folder the game's recorded music is in, and the word in the title music's file name.
const MUSIC_FOLDER: &str = "AudioRes/Stream";
const TITLE_MUSIC_WORD: &str = "title";
/// Largest music file read.
const MAX_MUSIC_BYTES: u64 = 96 << 20;

/// Decodes a music stream given its path under `files/`.
pub fn load_music(game: &GameDir, rel: &str) -> Option<Music> {
    if game.file_size(rel)? > MAX_MUSIC_BYTES {
        return None;
    }
    let stream = crate::formats::ast::decode(&game.read(rel)?)?;
    Some(Music {
        samples: Arc::new(stream.samples),
        rate: stream.sample_rate,
        loop_start: stream.loop_start,
        loop_end: stream.loop_end,
        source: rel.to_string(),
    })
}

/// The game's title-screen music: the stream with "title" in its name (the shortest such name
/// if there are several).
pub fn find_title_music(game: &GameDir) -> Option<Music> {
    let mut names: Vec<String> = game
        .files_in(MUSIC_FOLDER)
        .into_iter()
        .filter(|n| {
            let lower = n.to_ascii_lowercase();
            lower.ends_with(".ast") && lower.contains(TITLE_MUSIC_WORD)
        })
        .collect();
    names.sort_by_key(|n| (n.len(), n.to_ascii_lowercase()));
    names
        .iter()
        .find_map(|n| load_music(game, &format!("{MUSIC_FOLDER}/{n}")))
}

/// A picture from a localized layout archive, in the first language that has it.
fn localized_image(game: &GameDir, (archive, inner): (&str, &str)) -> Option<Image> {
    languages(game)
        .iter()
        .find_map(|lang| {
            load_image(
                game,
                &format!("LocalizeData/{lang}/LayoutData/{archive}:{inner}"),
            )
        })
        .or_else(|| load_image(game, &format!("LayoutData/{archive}:{inner}")))
        .map(as_mask)
}

fn load_kit(game: &GameDir) -> Kit {
    Kit {
        button: first_image(game, &KIT_BUTTON),
        panel: first_image(game, &KIT_PANEL),
        pointer: first_image(game, &KIT_POINTER),
        pointer_shadow: first_image(game, &KIT_POINTER_SHADOW),
        pointer_grip: first_image(game, &KIT_POINTER_GRIP),
        pointer_grip_shadow: first_image(game, &KIT_POINTER_GRIP_SHADOW),
        back_arrow: first_image(game, &KIT_BACK_ARROW),
        // Only a texture that really is solid can stand for a flat fill.
        filler: first_image(game, &KIT_FILLER).filter(|i| i.rgba.iter().all(|b| *b == 255)),
        star: first_image(game, &KIT_STAR),
        frame: first_image(game, &KIT_FRAME),
        arrow: first_image(game, &KIT_ARROW),
        check: first_image(game, &KIT_CHECK),
        cross: first_image(game, &KIT_CROSS),
        power_star: first_image(game, &KIT_POWER_STAR),
        ship: first_image(game, &KIT_SHIP),
        portrait: first_image(game, &KIT_PORTRAIT),
        luma: first_image(game, &KIT_LUMA),
        title_luma: first_image(game, &KIT_TITLE_LUMA),
        minus: localized_image(game, KIT_MINUS),
        square: first_image(game, &KIT_SQUARE),
        plate: first_image(game, &KIT_PLATE),
        plate_outline: first_image(game, &KIT_PLATE_OUTLINE),
        balloon: first_image(game, &KIT_BALLOON),
        balloon_outline: first_image(game, &KIT_BALLOON_OUTLINE),
        dot: first_image(game, &KIT_DOT),
        up_down: first_image(game, &KIT_UP_DOWN),
    }
}

/// The sky of the first `count` world maps, in world order.
fn load_world_skies(game: &GameDir, count: usize) -> Vec<Image> {
    let Some(archive) = open_archive(game, WORLD_SKIES) else {
        return Vec::new();
    };
    (1..=count.min(WORLD_SKY_COUNT))
        .map_while(|n| {
            let file = archive.find_suffix(&format!("/MyWorldMapBG{n}.tpl"))?;
            let mut image = decode_pictures(archive.bytes(file), file.name())
                .into_iter()
                .next()?;
            image.name = format!("{WORLD_SKIES}:{}#0", file.path);
            Some(image)
        })
        .collect()
}

/// The game's name as it writes it for the Wii Menu, or failing that its banner title.
fn find_game_title(game: &GameDir) -> Option<String> {
    for lang in languages(game) {
        let rel = format!("LocalizeData/{lang}/MessageData/SystemMessage.arc");
        let Some(archive) = open_archive(game, &rel) else {
            continue;
        };
        for file in archive.with_extension("msbt") {
            let Some(messages) = crate::formats::msbt::decode(archive.bytes(file)) else {
                continue;
            };
            if let Some(title) = crate::formats::msbt::find(&messages, "WiiMessage_Title") {
                let title = title.trim();
                if !title.is_empty() {
                    return Some(title.to_string());
                }
            }
        }
    }
    None
}

/// A logo made of one picture, sized as the picture.
fn single_piece_logo(image: Image) -> Logo {
    let (w, h) = (image.width as f32, image.height as f32);
    Logo {
        bounds: [-w * 0.5, -h * 0.5, w * 0.5, h * 0.5],
        pieces: vec![LogoPiece {
            image,
            pane: String::new(),
            x: 0.0,
            y: 0.0,
            width: w,
            height: h,
            tint: [255, 255, 255],
            alpha: 1.0,
            glow: false,
        }],
    }
}

/// Assembles the logo from the archive's layout file: every visible picture pane with one
/// texture, at the place and size the layout gives it.
fn logo_from_layout(rel: &str, archive: &Archive) -> Option<Logo> {
    let layout = archive
        .with_extension("brlyt")
        .find_map(|file| brlyt::decode(archive.bytes(file)))?;
    let mut pieces: Vec<LogoPiece> = Vec::new();
    for pane in &layout.pictures {
        if !pane.visible || pane.alpha < 0.02 || pane.textures.len() != 1 {
            continue;
        }
        // Panes for the Japanese release's sub-title are in every region's file; the game hides
        // them elsewhere.
        if pane.name.contains("Jp") {
            continue;
        }
        let Some(file) = archive.find_suffix(&format!("/{}", pane.textures[0])) else {
            continue;
        };
        let Some(image) = decode_pictures(archive.bytes(file), file.name())
            .into_iter()
            .next()
        else {
            continue;
        };
        // Tiny single-colour textures are fillers for flashes and fades.
        if image.width < 16 || image.height < 16 {
            continue;
        }
        let glow = !is_colour(image.format) && !matches!(image.format, gxtex::IA4 | gxtex::IA8);
        let mut image = as_mask(image);
        image.name = format!("{rel}:{}#0", file.path);
        pieces.push(LogoPiece {
            image,
            pane: pane.name.clone(),
            x: pane.x,
            y: pane.y,
            width: pane.width,
            height: pane.height,
            tint: [pane.white[0], pane.white[1], pane.white[2]],
            alpha: pane.alpha,
            glow,
        });
    }
    // The main picture is the largest solid one. Glows listed after it are sweeps and shines
    // that only make sense animated, so they are left out unless they are small marks.
    let main = pieces
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.glow)
        .max_by(|a, b| (a.1.width * a.1.height).total_cmp(&(b.1.width * b.1.height)))
        .map(|(i, _)| i)?;
    let mut index = 0;
    pieces.retain(|p| {
        let keep = !(p.glow && index > main && p.width.max(p.height) > 40.0);
        index += 1;
        keep
    });
    let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for p in pieces.iter().filter(|p| !p.glow) {
        bounds[0] = bounds[0].min(p.x - p.width * 0.5);
        bounds[1] = bounds[1].min(p.y - p.height * 0.5);
        bounds[2] = bounds[2].max(p.x + p.width * 0.5);
        bounds[3] = bounds[3].max(p.y + p.height * 0.5);
    }
    Some(Logo { pieces, bounds })
}

/// The title logo: assembled from its layout when the archive has one, otherwise the largest
/// colour picture of the archive.
fn build_logo(game: &GameDir) -> Option<Logo> {
    logo_archives(game).into_iter().find_map(|rel| {
        let archive = open_archive(game, &rel)?;
        logo_from_layout(&rel, &archive).or_else(|| {
            archive_pictures(&rel, &archive)
                .into_iter()
                .max_by_key(|(_, image)| (is_colour(image.format), image.pixel_count()))
                .map(|(reference, mut image)| {
                    image.name = reference;
                    single_piece_logo(image)
                })
        })
    })
}

/// Builds backdrop layers from a sky model's textures: its star field repeated twice at
/// different sizes for depth, and its cloud textures as tinted bands along the bottom.
fn backdrop_from(pictures: Vec<(String, Image)>) -> Vec<BackdropLayer> {
    let named = |(reference, mut image): (String, Image)| -> Image {
        image.name = reference;
        as_mask(image)
    };
    let area = |image: &Image| image.pixel_count();
    let stars = pictures
        .iter()
        .filter(|(_, i)| {
            is_colour(i.format) && i.coverage() > 0.98 && i.width >= 32 && i.height >= 32
        })
        .max_by_key(|(_, i)| area(i))
        .cloned()
        .map(named);
    let mut clouds: Vec<Image> = pictures
        .iter()
        .filter(|(_, i)| {
            !is_colour(i.format)
                && (0.08..=0.85).contains(&i.coverage())
                && i.width >= MIN_BACKDROP_SIDE
                && i.height >= MIN_BACKDROP_SIDE
        })
        .cloned()
        .map(named)
        .collect();
    clouds.sort_by_key(|i| std::cmp::Reverse(area(i)));

    let mut layers = Vec::new();
    if let Some(stars) = stars {
        layers.push(BackdropLayer {
            image: stars.clone(),
            kind: LayerKind::Tile { tile_height: 0.34 },
            tint: [255, 255, 255],
            opacity: 1.0,
            additive: false,
            drift: 0.004,
        });
        layers.push(BackdropLayer {
            image: stars,
            kind: LayerKind::Tile { tile_height: 0.61 },
            tint: [170, 190, 255],
            opacity: 0.55,
            additive: true,
            drift: 0.009,
        });
    }
    let bands = [
        (
            LayerKind::Band {
                top: 0.52,
                bottom: 1.04,
            },
            [84, 112, 216],
            0.66,
            0.010,
        ),
        (
            LayerKind::Band {
                top: 0.44,
                bottom: 0.62,
            },
            [150, 118, 226],
            0.24,
            -0.006,
        ),
    ];
    for (image, (kind, tint, opacity, drift)) in clouds.into_iter().zip(bands) {
        layers.push(BackdropLayer {
            image,
            kind,
            tint,
            opacity,
            additive: false,
            drift,
        });
    }
    if layers.is_empty() {
        // Neither stars nor clouds: repeat the model's largest textures, as they are.
        let mut rest: Vec<Image> = pictures
            .into_iter()
            .filter(|(_, i)| i.width >= MIN_BACKDROP_SIDE && i.height >= MIN_BACKDROP_SIDE)
            .map(named)
            .collect();
        rest.sort_by_key(|i| std::cmp::Reverse(area(i)));
        for (n, image) in rest.into_iter().take(MAX_BACKDROP_LAYERS).enumerate() {
            layers.push(BackdropLayer {
                image,
                kind: LayerKind::Tile {
                    tile_height: 1.0 + 0.45 * n as f32,
                },
                tint: [255, 255, 255],
                opacity: if n == 0 { 1.0 } else { 0.6 },
                additive: n > 0,
                drift: 0.004 * (n as f32 + 1.0),
            });
        }
    }
    layers
}

/// Layout archives that hold the title logo, best match first.
fn logo_archives(game: &GameDir) -> Vec<String> {
    let mut out = Vec::new();
    for word in ["titlelogo", "logo"] {
        for folder in layout_folders(game) {
            for name in game.files_in(&folder) {
                let rel = format!("{folder}/{name}");
                if is_archive_name(&name)
                    && name.to_ascii_lowercase().contains(word)
                    && !out.contains(&rel)
                {
                    out.push(rel);
                }
            }
        }
    }
    out
}

/// Sky model archives usable as a backdrop, best match first.
fn sky_archives(game: &GameDir) -> Vec<String> {
    // Earlier words win; anything else with "sky" in its name follows in name order.
    const PREFERRED: [&str; 6] = [
        "fileselect",
        "title",
        "galaxysky",
        "milkyway",
        "starry",
        "space",
    ];
    let mut names: Vec<String> = game
        .files_in("ObjectData")
        .into_iter()
        .filter(|n| is_archive_name(n) && n.to_ascii_lowercase().contains("sky"))
        .collect();
    names.sort_by_key(|n| {
        let lower = n.to_ascii_lowercase();
        (
            PREFERRED
                .iter()
                .position(|w| lower.contains(w))
                .unwrap_or(PREFERRED.len()),
            lower,
        )
    });
    names
        .into_iter()
        .map(|n| format!("ObjectData/{n}"))
        .collect()
}

/// Resolves an image reference: `<file under files/>[:<path inside archive>][#index]`.
pub fn load_image(game: &GameDir, reference: &str) -> Option<Image> {
    let (path, index) = match reference.rsplit_once('#') {
        Some((path, index)) => (path, index.parse::<usize>().ok()?),
        None => (reference, 0),
    };
    let pictures = match path.split_once(':') {
        Some((rel, inner)) => {
            let archive = open_archive(game, rel)?;
            let file = archive.find_suffix(inner)?;
            decode_pictures(archive.bytes(file), file.name())
        }
        None => decode_pictures(&game.read(path)?, path.rsplit('/').next()?),
    };
    let mut image = pictures.into_iter().nth(index)?;
    image.name = reference.to_string();
    Some(image)
}

/// Resolves a font reference: `<file under files/>[:<path inside archive>]`.
pub fn load_font(game: &GameDir, reference: &str) -> Option<BitmapFont> {
    match reference.split_once(':') {
        Some((rel, inner)) => {
            let archive = open_archive(game, rel)?;
            let file = archive.find_suffix(inner)?;
            brfnt::decode(archive.bytes(file), file.name())
        }
        None => brfnt::decode(&game.read(reference)?, reference.rsplit('/').next()?),
    }
}

/// Reads every wave table under `AudioRes`. The tables live in sound-bank files that may be
/// compressed and may be wrapped in an archive, so each candidate file is unwrapped and searched.
pub fn find_wave_groups(game: &GameDir) -> Vec<WaveGroup> {
    let mut out: Vec<WaveGroup> = Vec::new();
    for folder in [
        "AudioRes/Info",
        "AudioRes",
        "AudioRes/Banks",
        "AudioRes/Seqs",
    ] {
        for name in game.files_in(folder) {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".aw") || lower.ends_with(".ast") {
                continue;
            }
            let rel = format!("{folder}/{name}");
            if game
                .file_size(&rel)
                .is_none_or(|size| size > MAX_ARCHIVE_BYTES)
            {
                continue;
            }
            let Some(bytes) = game.read(&rel).and_then(yaz0::decode_if_needed) else {
                continue;
            };
            let mut groups = jaudio::find_wave_groups(&bytes);
            if groups.is_empty() {
                if let Some(archive) = Archive::open(bytes) {
                    for file in &archive.files {
                        groups.extend(jaudio::find_wave_groups(archive.bytes(file)));
                    }
                }
            }
            for group in groups {
                if !out
                    .iter()
                    .any(|g| g.aw_name.eq_ignore_ascii_case(&group.aw_name))
                {
                    out.push(group);
                }
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

/// The game's sound bank file, decompressed: the first file under `AudioRes` that is one.
pub fn find_sound_bank(game: &GameDir) -> Option<Vec<u8>> {
    for folder in ["AudioRes", "AudioRes/Info", "AudioRes/Banks"] {
        for name in game.files_in(folder) {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".aw") || lower.ends_with(".ast") {
                continue;
            }
            let rel = format!("{folder}/{name}");
            if game
                .file_size(&rel)
                .is_none_or(|size| size > MAX_ARCHIVE_BYTES)
            {
                continue;
            }
            let Some(bytes) = game.read(&rel).and_then(yaz0::decode_if_needed) else {
                continue;
            };
            if SoundBank::parse(&bytes).is_some() {
                return Some(bytes);
            }
            if let Some(archive) = Archive::open(bytes) {
                for file in &archive.files {
                    if SoundBank::parse(archive.bytes(file)).is_some() {
                        return Some(archive.bytes(file).to_vec());
                    }
                }
            }
        }
    }
    None
}

/// Sample rate the game's sound effects are played into.
const EFFECT_RATE: u32 = 32_000;

/// Plays one of the game's sound effects, by the game's name for it, into a [`Sound`].
pub fn render_effect(game: &GameDir, bank: &SoundBank, name: &str) -> Option<Sound> {
    let samples = bank.render(name, EFFECT_RATE, |aw_name, info| {
        let rel = aw_path(game, aw_name)?;
        let data = game.read_range(&rel, info.offset as u64, info.length as usize)?;
        jaudio::decode_wave(
            &WaveInfo {
                offset: 0,
                ..info.clone()
            },
            &data,
        )
    })?;
    Some(Sound {
        samples: samples.into(),
        rate: EFFECT_RATE as f32,
        source: name.to_string(),
    })
}

/// The game's own menu sounds for each launcher action, most fitting first. The first one
/// that exists and can be played is used.
const HOVER_EFFECTS: [&str; 3] = [
    "SE_SY_BUTTON_CURSOR_ON",
    "SE_SY_CURSOR_1",
    "SE_SY_TALK_FOCUS_ITEM",
];
const SELECT_EFFECTS: [&str; 3] = ["SE_SY_DECIDE_1", "SE_SY_TALK_OK", "SE_SY_FILE_SELECTED"];
const BACK_EFFECTS: [&str; 2] = ["SE_SY_CANCEL_1", "SE_SY_TALK_SELECT_NO"];
const PLAY_EFFECTS: [&str; 4] = [
    "SE_SY_GAME_START",
    "SE_SY_TITLE_BUTTON_A",
    "SE_SY_FILE_SELECTED",
    "SE_SY_DECIDE_1",
];

/// A menu popping up over the game: the sound of the game's own pause menu appearing. Nothing
/// else stands in for it: a menu that opens silently is better than one that opens with the
/// sound of something being chosen.
const OPEN_EFFECTS: [&str; 1] = ["SE_SY_PAUSE_ON"];

/// Where an `.aw` file is on disk.
fn aw_path(game: &GameDir, aw_name: &str) -> Option<String> {
    ["AudioRes/Waves", "AudioRes/Banks", "AudioRes"]
        .iter()
        .map(|folder| format!("{folder}/{aw_name}"))
        .find(|rel| game.file_size(rel).is_some())
}

fn decode_sound(game: &GameDir, group: &WaveGroup, index: usize) -> Option<Sound> {
    let info = group.waves.get(index)?;
    let rel = aw_path(game, &group.aw_name)?;
    let data = game.read_range(&rel, info.offset as u64, info.length as usize)?;
    // The wave's offset is relative to the file; the slice starts at the wave.
    let local = WaveInfo {
        offset: 0,
        ..info.clone()
    };
    let pcm = jaudio::decode_wave(&local, &data)?;
    if pcm.is_empty() || !(info.sample_rate.is_finite() && info.sample_rate >= 1000.0) {
        return None;
    }
    let mut samples: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
    // A short fade at both ends hides clicks from samples that do not start or end at zero.
    let fade = (info.sample_rate * 0.004) as usize;
    let n = samples.len();
    for i in 0..fade.min(n / 2) {
        let g = i as f32 / fade as f32;
        samples[i] *= g;
        samples[n - 1 - i] *= g;
    }
    Some(Sound {
        samples: samples.into(),
        rate: info.sample_rate,
        source: format!("{}#{index}", group.aw_name),
    })
}

/// Resolves a sound reference: the game's name for a sound effect (`SE_SY_DECIDE_1`), or one
/// raw wave as `<aw file name>#<wave index>`.
pub fn load_sound(
    game: &GameDir,
    groups: &[WaveGroup],
    bank: Option<&SoundBank>,
    reference: &str,
) -> Option<Sound> {
    match reference.rsplit_once('#') {
        Some((aw_name, index)) => {
            let group = groups
                .iter()
                .find(|g| g.aw_name.eq_ignore_ascii_case(aw_name))?;
            decode_sound(game, group, index.parse().ok()?)
        }
        None => render_effect(game, bank?, reference),
    }
}

/// True for a wave short enough to be an interface blip rather than a voice line or a loop.
fn is_blip(info: &WaveInfo) -> bool {
    !info.looped && (0.03..=1.2).contains(&info.seconds()) && info.sample_rate >= 8000.0
}

/// Words in a wave file's name that mark it as interface sounds, most likely first.
const INTERFACE_WORDS: [&str; 6] = ["sys", "menu", "cursor", "select", "home", "common"];

/// Chooses four interface sounds from the wave file whose name says it holds interface sounds:
/// shortest first (hover, select, back) and longest last (play). When no file's name says so,
/// nothing is chosen: a silent launcher is better than one that plays a random voice clip on
/// every hover. The sounds can then be picked by hand in the override file.
fn pick_sounds(game: &GameDir, groups: &[WaveGroup]) -> SoundSet {
    let rank = |group: &WaveGroup| -> Option<usize> {
        let lower = group.aw_name.to_ascii_lowercase();
        INTERFACE_WORDS.iter().position(|w| lower.contains(w))
    };
    let mut candidates: Vec<(usize, &WaveGroup)> = groups
        .iter()
        .filter(|g| g.waves.iter().filter(|w| is_blip(w)).count() >= 4)
        .filter(|g| aw_path(game, &g.aw_name).is_some())
        .filter_map(|g| rank(g).map(|r| (r, g)))
        .collect();
    candidates.sort_by_key(|(r, _)| *r);
    let Some((_, group)) = candidates.first() else {
        return SoundSet::default();
    };

    let mut blips: Vec<usize> = (0..group.waves.len())
        .filter(|i| is_blip(&group.waves[*i]))
        .collect();
    blips.sort_by(|a, b| {
        group.waves[*a]
            .seconds()
            .total_cmp(&group.waves[*b].seconds())
    });
    let at = |fraction: f32| -> usize { blips[((blips.len() - 1) as f32 * fraction) as usize] };
    SoundSet {
        hover: decode_sound(game, group, at(0.0)),
        select: decode_sound(game, group, at(0.35)),
        back: decode_sound(game, group, at(0.6)),
        play: decode_sound(game, group, at(1.0)),
        open: None,
    }
}

// ---------------------------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------------------------

/// Smallest side a texture needs to be used as a backdrop layer.
const MIN_BACKDROP_SIDE: u32 = 64;
const MAX_BACKDROP_LAYERS: usize = 3;

/// Reads the game folder and decodes the launcher's look, starting with the game's title
/// music. Slow enough (it opens archives) to belong on a worker thread.
pub fn load(game: &GameDir, overrides: &ThemeOverrides) -> ThemeAssets {
    load_with_music(game, overrides, "")
}

/// Every font as the game has it, to choose from: with the HD texture pack's copies of them all
/// (each language has its own of each) some 300 MB of pictures were read, three fonts' of which
/// are used.
fn plain_fonts(game: &GameDir) -> Vec<FontEntry> {
    crate::formats::hd::with_pack(None, || find_fonts(game))
}

/// The font chosen, with the HD texture pack's copy of it if one is in use.
fn in_use(game: &GameDir, chosen: &FontEntry) -> BitmapFont {
    load_font(game, &chosen.reference).unwrap_or_else(|| chosen.font.clone())
}

/// The fonts the launcher letters with: its text, its titles, and the game's button pictures.
fn load_fonts(game: &GameDir, overrides: &ThemeOverrides, assets: &mut ThemeAssets) {
    let fonts = plain_fonts(game);
    assets.icon_font = fonts
        .iter()
        .find(|f| f.font.name.to_ascii_lowercase().contains("picture"))
        .map(|f| {
            assets.notes.push(format!("Button pictures: {}", f.reference));
            in_use(game, f)
        });
    let body = overrides.body_font.as_deref().and_then(|r| {
        load_font(game, r).map(|font| FontEntry {
            reference: r.to_string(),
            font,
        })
    });
    let picked = |title: bool| pick_font(&fonts, title).map(|f| FontEntry { reference: f.reference.clone(), font: in_use(game, f) });
    let body = body.or_else(|| picked(false));
    let title = overrides.title_font.as_deref().and_then(|r| {
        load_font(game, r).map(|font| FontEntry {
            reference: r.to_string(),
            font,
        })
    });
    let title = title.or_else(|| picked(true));
    match &body {
        Some(f) => assets.notes.push(format!("Text font: {}", f.reference)),
        None => assets.notes.push(format!(
            "No usable font found ({} font files seen), so there is nothing to draw text with",
            fonts.len()
        )),
    }
    if let Some(f) = &title {
        assets.notes.push(format!("Title font: {}", f.reference));
    }
    assets.body_font = body.map(|f| f.font);
    assets.title_font = title.map(|f| f.font);
}

/// The two fonts the button prompts are built from (see [`crate::prompts`]): the game's
/// picture font, and the font its text is lettered with.
pub fn prompt_fonts(game: &GameDir) -> Option<(BitmapFont, BitmapFont)> {
    let fonts = plain_fonts(game);
    let pictures = fonts.iter().find(|f| f.font.name.to_ascii_lowercase().contains("picture"))?;
    let text = pick_font(&fonts, false)?;
    Some((in_use(game, pictures), in_use(game, text)))
}

/// Writes every button prompt picture as one sheet (see [`crate::prompts::sheet`]) under the
/// default bindings: `prompts-1x.png` from the game's own art and, when the HD texture pack in
/// use has copies of both fonts, `prompts-4x.png` from those.
pub fn dump_prompts(game: &GameDir, out_dir: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(out_dir)?;
    let Some((pictures, text)) = prompt_fonts(game) else {
        return Ok(0);
    };
    let input = sb4_settings::InputSettings::default();
    let mut written = 0;
    for hd in [false, true] {
        let Some(art) = crate::prompts::Art::new(&pictures, &text, hd) else { continue };
        if hd && art.scale() == 1 {
            continue;
        }
        let sheet = crate::prompts::sheet(&art, &input);
        crate::util::write_png(&out_dir.join(format!("prompts-{}x.png", art.scale())), sheet.width, sheet.height, &sheet.rgba)?;
        written += 1;
    }
    Ok(written)
}

/// The logo: the picture the overrides name, or the one assembled the way the game's own title
/// layout arranges it.
fn load_logo(game: &GameDir, overrides: &ThemeOverrides) -> Option<Logo> {
    overrides
        .logo
        .as_deref()
        .and_then(|r| load_image(game, r))
        .map(single_piece_logo)
        .or_else(|| build_logo(game))
}

/// Only what the settings screen is drawn and heard with: the fonts, the logo, the window,
/// button, field and picture pieces, the first world's sky (for the Display page's preview)
/// and the interface sounds, without the launcher's backdrop and music. The game reads this
/// for its own settings menu, which is the launcher's settings screen.
pub fn load_menu(game: &GameDir, overrides: &ThemeOverrides) -> ThemeAssets {
    let mut assets = ThemeAssets::default();
    load_fonts(game, overrides, &mut assets);
    assets.logo = load_logo(game, overrides);
    assets.worlds = load_world_skies(game, 1);
    assets.kit = load_kit(game);
    load_sounds(game, overrides, &mut assets);
    assets
}

/// The interface sounds: the game's own menu sound effects, played from its sound bank;
/// without a bank, raw waves from a file whose name marks it as interface sounds. The override
/// file's choices come first.
fn load_sounds(game: &GameDir, overrides: &ThemeOverrides, assets: &mut ThemeAssets) {
    let bank_bytes = find_sound_bank(game);
    let bank = bank_bytes.as_deref().and_then(SoundBank::parse);
    let groups = match &bank {
        Some(bank) => bank.wave_groups.clone(),
        None => find_wave_groups(game),
    };
    let effect = |names: &[&str]| -> Option<Sound> {
        let bank = bank.as_ref()?;
        names
            .iter()
            .find_map(|name| render_effect(game, bank, name))
    };
    let mut sounds = SoundSet {
        hover: effect(&HOVER_EFFECTS),
        select: effect(&SELECT_EFFECTS),
        back: effect(&BACK_EFFECTS),
        play: effect(&PLAY_EFFECTS),
        open: effect(&OPEN_EFFECTS),
    };
    if sounds.count() == 0 {
        sounds = pick_sounds(game, &groups);
    }
    let chosen = |reference: &Option<String>, auto: Option<Sound>| -> Option<Sound> {
        reference
            .as_deref()
            .and_then(|r| load_sound(game, &groups, bank.as_ref(), r))
            .or(auto)
    };
    sounds = SoundSet {
        hover: chosen(&overrides.sounds.hover, sounds.hover),
        select: chosen(&overrides.sounds.select, sounds.select),
        back: chosen(&overrides.sounds.back, sounds.back),
        play: chosen(&overrides.sounds.play, sounds.play),
        open: chosen(&overrides.sounds.open, sounds.open),
    };
    if sounds.count() == 0 {
        assets.notes.push(format!(
            "No interface sounds chosen ({} wave files listed; pick them in {THEME_FILE_NAME})",
            groups.len()
        ));
    } else {
        for (role, sound) in [
            ("hover", &sounds.hover),
            ("select", &sounds.select),
            ("back", &sounds.back),
            ("play", &sounds.play),
            ("open", &sounds.open),
        ] {
            if let Some(sound) = sound {
                assets
                    .notes
                    .push(format!("Sound ({role}): {}", sound.source));
            }
        }
    }
    assets.sounds = sounds;
}

pub fn load_with_music(game: &GameDir, overrides: &ThemeOverrides, track: &str) -> ThemeAssets {
    let mut assets = ThemeAssets::default();

    // Fonts.
    load_fonts(game, overrides, &mut assets);

    // Logo: assembled the way the game's own title layout arranges it.
    assets.logo = load_logo(game, overrides);
    match &assets.logo {
        Some(logo) => {
            let names: Vec<&str> = logo
                .pieces
                .iter()
                .map(|p| p.image.name.rsplit('/').next().unwrap_or(&p.image.name))
                .collect();
            let names = names.join(", ");
            assets.notes.push(match logo.pieces.len() {
                1 => format!("Logo: 1 piece: {names}"),
                count => format!("Logo: {count} pieces: {names}"),
            });
        }
        None => assets.notes.push("No logo picture found".into()),
    }

    // Backdrop: the first sky model that yields any layers.
    assets.backdrop = match &overrides.backdrop {
        Some(refs) => refs
            .iter()
            .filter_map(|r| load_image(game, r))
            .enumerate()
            .map(|(n, image)| BackdropLayer {
                image: as_mask(image),
                kind: LayerKind::Tile {
                    tile_height: 1.0 + 0.45 * n as f32,
                },
                tint: [255, 255, 255],
                opacity: if n == 0 { 1.0 } else { 0.6 },
                additive: n > 0,
                drift: 0.004 * (n as f32 + 1.0),
            })
            .collect(),
        None => sky_archives(game)
            .into_iter()
            .find_map(|rel| {
                let archive = open_archive(game, &rel)?;
                let layers = backdrop_from(archive_pictures(&rel, &archive));
                (!layers.is_empty()).then_some(layers)
            })
            .unwrap_or_default(),
    };
    if assets.backdrop.is_empty() {
        assets.notes.push("No backdrop textures found".into());
    } else {
        for layer in &assets.backdrop {
            let kind = match layer.kind {
                LayerKind::Tile { .. } => "Tiled",
                LayerKind::Band { .. } => "Band",
            };
            assets.notes.push(format!(
                "{kind} backdrop: {}, {}x{}",
                layer.image.name, layer.image.width, layer.image.height
            ));
        }
    }

    // The world maps' skies, behind everything on the main screen.
    assets.worlds = load_world_skies(game, WORLD_SKY_COUNT);
    assets.notes.push(match assets.worlds.len() {
        0 => "No world map skies found".to_string(),
        n => format!("World skies: {n} from {WORLD_SKIES}"),
    });

    // Interface pieces: frames, arrows, marks, portraits, the pointer.
    assets.kit = load_kit(game);
    assets.notes.push(format!(
        "Interface pieces found: {} of {}",
        assets.kit.count(),
        assets.kit.pieces().len()
    ));
    assets.game_title = find_game_title(game);
    assets.tracks = crate::jukebox::find_tracks(game);
    assets
        .notes
        .push(format!("Music tracks named: {}", assets.tracks.len()));

    // Sounds: the game's own menu sound effects.
    load_sounds(game, overrides, &mut assets);

    // Music: the stream asked for, or the game's title-screen stream.
    assets.music = overrides
        .music
        .as_deref()
        .and_then(|rel| load_music(game, rel))
        .or_else(|| {
            (!track.is_empty())
                .then(|| load_music(game, track))
                .flatten()
        })
        .or_else(|| find_title_music(game));
    match &assets.music {
        Some(music) => assets.notes.push(format!(
            "Music: {} ({:.0} s, loops from {:.1} s)",
            music.source,
            music.seconds(),
            music.loop_start as f32 / music.rate.max(1) as f32
        )),
        None => assets.notes.push("No title music stream found".into()),
    }
    assets
}

// ---------------------------------------------------------------------------------------------
// Listing and dumping, for choosing overrides
// ---------------------------------------------------------------------------------------------

/// Every file under `files/` whose path contains `filter` (case-insensitive), at most four
/// folders deep.
fn matching_files(game: &GameDir, filter: &str) -> Vec<String> {
    fn walk(game: &GameDir, folder: &str, depth: usize, filter: &str, out: &mut Vec<String>) {
        for name in game.files_in(folder) {
            let rel = if folder.is_empty() {
                name.clone()
            } else {
                format!("{folder}/{name}")
            };
            if rel.to_ascii_lowercase().contains(filter) {
                out.push(rel);
            }
        }
        if depth < 4 {
            for name in game.folders_in(folder) {
                let rel = if folder.is_empty() {
                    name
                } else {
                    format!("{folder}/{name}")
                };
                walk(game, &rel, depth + 1, filter, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(game, "", 0, &filter.to_ascii_lowercase(), &mut out);
    out
}

/// Every archive under `files/` whose path contains `filter` (case-insensitive).
fn matching_archives(game: &GameDir, filter: &str) -> Vec<String> {
    let mut out = matching_files(game, filter);
    out.retain(|rel| is_archive_name(rel));
    out
}

/// A text report of the assets the launcher can use, with the reference for each. With a
/// `filter`, also lists every picture in archives whose path contains it.
pub fn list_assets(game: &GameDir, filter: Option<&str>) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "Game files: {}", game.files.display());

    let _ = writeln!(out, "\n[fonts]");
    let fonts = find_fonts(game);
    for f in &fonts {
        let _ = writeln!(
            out,
            "  {}   cell {}x{}, {} glyphs, {} sheet(s){}",
            f.reference,
            f.font.cell_width,
            f.font.cell_height,
            f.font.glyphs.len(),
            f.font.sheets.len(),
            if f.font.covers(REQUIRED_TEXT) {
                ""
            } else {
                "  (no Latin letters)"
            }
        );
        if f.font.covers(REQUIRED_TEXT) {
            // Which symbols the font can draw, for choosing arrows and marks.
            let symbols: String = SYMBOL_CANDIDATES
                .chars()
                .filter(|c| f.font.glyphs.contains_key(c))
                .collect();
            let _ = writeln!(out, "      symbols: {symbols}");
        }
    }
    if fonts.is_empty() {
        let _ = writeln!(out, "  none found");
    }

    let _ = writeln!(out, "\n[logo archives]");
    for rel in logo_archives(game) {
        let _ = writeln!(out, "  {rel}");
    }
    let _ = writeln!(out, "\n[sky archives]");
    for rel in sky_archives(game) {
        let _ = writeln!(out, "  {rel}");
    }

    if let Some(filter) = filter {
        let _ = writeln!(out, "\n[pictures in archives matching \"{filter}\"]");
        for rel in matching_archives(game, filter) {
            let Some(archive) = open_archive(game, &rel) else {
                continue;
            };
            for (reference, image) in archive_pictures(&rel, &archive) {
                let _ = writeln!(
                    out,
                    "  {reference}   {}x{} fmt {} coverage {:.2}",
                    image.width,
                    image.height,
                    image.format,
                    image.coverage()
                );
            }
            // The boxes its layouts build from those pictures, with the colours they use.
            for file in archive.files.iter().filter(|f| f.extension() == "brlyt") {
                let Some(layout) = brlyt::decode(archive.bytes(file)) else {
                    continue;
                };
                for w in &layout.windows {
                    let material = |m: &brlyt::Material| {
                        format!("{} black {:?} white {:?}", m.textures.join("+"), m.black, m.white)
                    };
                    let _ = writeln!(
                        out,
                        "  {rel}:{} window {} at {:.0},{:.0} {:.0}x{:.0} alpha {:.2}{} inflate {:?}\n      content corners {:?} {}",
                        file.path,
                        w.name,
                        w.x,
                        w.y,
                        w.width,
                        w.height,
                        w.alpha,
                        if w.visible { "" } else { " hidden" },
                        w.inflation,
                        w.corners,
                        material(&w.content)
                    );
                    for (m, flip) in &w.frames {
                        let _ = writeln!(out, "      frame flip {flip}: {}", material(m));
                    }
                }
                for p in &layout.pictures {
                    let _ = writeln!(
                        out,
                        "  {rel}:{} picture {} at {:.0},{:.0} {:.0}x{:.0} alpha {:.2}{}: {} black {:?} white {:?}",
                        file.path,
                        p.name,
                        p.x,
                        p.y,
                        p.width,
                        p.height,
                        p.alpha,
                        if p.visible { "" } else { " hidden" },
                        p.textures.join("+"),
                        p.black,
                        p.white
                    );
                }
            }
        }
    }

    let bank_bytes = find_sound_bank(game);
    let bank = bank_bytes.as_deref().and_then(SoundBank::parse);
    let _ = writeln!(out, "\n[sound effects]");
    match &bank {
        None => {
            let _ = writeln!(out, "  no sound bank found");
        }
        Some(bank) => {
            for (group, names) in bank.sound_names() {
                let _ = writeln!(out, "  {group}: {} sounds", names.len());
                let Some(filter) = filter else { continue };
                for name in names.iter().filter(|n| {
                    n.to_ascii_lowercase()
                        .contains(&filter.to_ascii_lowercase())
                }) {
                    let playable = match render_effect(game, bank, name) {
                        Some(sound) => format!("{:.2}s", sound.samples.len() as f32 / sound.rate),
                        None => "not playable by the launcher".to_string(),
                    };
                    let _ = writeln!(out, "    {name}   {playable}");
                }
            }
        }
    }

    let _ = writeln!(out, "\n[wave files]");
    let groups = match &bank {
        Some(bank) => bank.wave_groups.clone(),
        None => find_wave_groups(game),
    };
    for group in &groups {
        let blips = group.waves.iter().filter(|w| is_blip(w)).count();
        let on_disk = if aw_path(game, &group.aw_name).is_some() {
            ""
        } else {
            "  (file missing)"
        };
        let _ = writeln!(
            out,
            "  {}   {} waves, {blips} short{on_disk}",
            group.aw_name,
            group.waves.len()
        );
        if filter.is_some_and(|f| {
            group
                .aw_name
                .to_ascii_lowercase()
                .contains(&f.to_ascii_lowercase())
        }) {
            for (i, w) in group.waves.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "    {}#{i}   {:.3}s {} Hz fmt {}{}",
                    group.aw_name,
                    w.seconds(),
                    w.sample_rate,
                    w.format,
                    if w.looped { " looped" } else { "" }
                );
            }
        }
    }
    if groups.is_empty() {
        let _ = writeln!(out, "  none found");
    }

    let _ = writeln!(out, "\n[automatic choice]");
    for note in load(game, &ThemeOverrides::default()).notes {
        let _ = writeln!(out, "  {note}");
    }
    out
}

fn safe_name(reference: &str) -> String {
    reference
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Writes pictures (PNG), font sheets (PNG) and sounds (WAV) from archives and wave files whose
/// path contains `filter` into `out_dir`, so overrides can be chosen by looking and listening.
/// The output is copies of game data: keep it out of the repository.
pub fn dump_assets(game: &GameDir, filter: &str, out_dir: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(out_dir)?;
    let mut written = 0;
    for rel in matching_archives(game, filter) {
        let Some(archive) = open_archive(game, &rel) else {
            continue;
        };
        for (reference, image) in archive_pictures(&rel, &archive) {
            let path = out_dir.join(format!("{}.png", safe_name(&reference)));
            crate::util::write_png(&path, image.width, image.height, &image.rgba)?;
            written += 1;
        }
        for file in archive.with_extension("brfnt") {
            let Some(font) = brfnt::decode(archive.bytes(file), file.name()) else {
                continue;
            };
            for (i, sheet) in font.sheets.iter().enumerate() {
                let name = safe_name(&format!("{rel}:{}#sheet{i}", file.path));
                crate::util::write_png(
                    &out_dir.join(format!("{name}.png")),
                    sheet.width,
                    sheet.height,
                    &sheet.rgba,
                )?;
                written += 1;
            }
        }
    }
    let lower = filter.to_ascii_lowercase();
    // Sound effects whose name contains the filter, played the way the launcher plays them.
    let bank_bytes = find_sound_bank(game);
    if let Some(bank) = bank_bytes.as_deref().and_then(SoundBank::parse) {
        if !lower.is_empty() {
            let names: Vec<String> = bank
                .sound_names()
                .into_iter()
                .flat_map(|(_, names)| names)
                .filter(|n| n.to_ascii_lowercase().contains(&lower))
                .take(200)
                .collect();
            for name in names {
                let Some(sound) = render_effect(game, &bank, &name) else {
                    continue;
                };
                let path = out_dir.join(format!("{}.wav", safe_name(&name)));
                crate::util::write_wav(&path, sound.rate as u32, &sound.samples)?;
                written += 1;
            }
        }
    }
    for group in find_wave_groups(game) {
        if !group.aw_name.to_ascii_lowercase().contains(&lower) {
            continue;
        }
        for index in 0..group.waves.len() {
            let Some(sound) = decode_sound(game, &group, index) else {
                continue;
            };
            let path = out_dir.join(format!("{}.wav", safe_name(&sound.source)));
            crate::util::write_wav(&path, sound.rate as u32, &sound.samples)?;
            written += 1;
        }
    }
    Ok(written)
}

#[cfg(any(test, feature = "test-support"))]
pub mod tests {
    #[cfg(test)]
    use super::*;
    use crate::formats::encode::{
        FontSpec, GlyphSpec, TextureSpec, WaveSpec, brfnt_build, model_build, rarc_build,
        tpl_build, wsys_build, yaz0_encode,
    };
    use crate::formats::gxtex;
    use std::path::PathBuf;

    /// A font whose every glyph is a solid block, covering the characters the launcher needs.
    fn block_font(cell: u32) -> Vec<u8> {
        let codes: Vec<u16> = (0x20u16..=0x7E).collect();
        brfnt_build(&FontSpec {
            cell_width: cell,
            cell_height: cell + 4,
            baseline: cell as i8,
            line_feed: cell as i8 + 6,
            sheet_width: 256,
            sheet_height: 256,
            sheet_format: gxtex::I4,
            alter_code: b'?' as u16,
            glyphs: codes
                .iter()
                .map(|&code| GlyphSpec {
                    code,
                    left: 0,
                    width: (cell - 2) as u8,
                    advance: cell as i8,
                    alpha: vec![255; (cell * (cell + 4)) as usize],
                })
                .collect(),
        })
    }

    fn flat(width: u32, height: u32, px: [u8; 4]) -> Vec<u8> {
        px.iter()
            .copied()
            .cycle()
            .take((width * height * 4) as usize)
            .collect()
    }

    fn tone(samples: usize) -> Vec<i16> {
        (0..samples).map(|i| ((i % 32) as i16 - 16) * 800).collect()
    }

    /// Writes a small folder laid out like an extracted game, built from test patterns, and
    /// returns its root. The caller removes it.
    pub fn build_test_game(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("sb4-launcher-assets-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |rel: &str, bytes: Vec<u8>| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };

        let fonts = rarc_build(
            "Font",
            &[
                ("messagefont26.brfnt", block_font(12)),
                ("menufont64.brfnt", block_font(20)),
                // Digits only: must never be chosen for text.
                ("numberfont.brfnt", {
                    let mut spec_codes = Vec::new();
                    spec_codes.extend(0x30u16..=0x39);
                    brfnt_build(&FontSpec {
                        cell_width: 10,
                        cell_height: 12,
                        baseline: 10,
                        line_feed: 14,
                        sheet_width: 128,
                        sheet_height: 64,
                        sheet_format: gxtex::I4,
                        alter_code: 0x30,
                        glyphs: spec_codes
                            .iter()
                            .map(|&code| GlyphSpec {
                                code,
                                left: 0,
                                width: 8,
                                advance: 9,
                                alpha: vec![255; 120],
                            })
                            .collect(),
                    })
                }),
            ],
        );
        put("files/LayoutData/Font.arc", yaz0_encode(&fonts));
        // An unrelated layout archive that must not confuse the search.
        let other = rarc_build(
            "Other",
            &[(
                "timg/Small.tpl",
                tpl_build(&[TextureSpec {
                    name: "s",
                    width: 8,
                    height: 8,
                    format: gxtex::RGBA8,
                    rgba: &flat(8, 8, [1, 2, 3, 255]),
                }]),
            )],
        );
        put("files/LayoutData/PauseMenu.arc", other);

        let big = flat(64, 32, [200, 100, 50, 255]);
        let small = flat(16, 16, [9, 9, 9, 255]);
        let glow = flat(32, 32, [180, 180, 180, 180]);
        let filler = flat(8, 8, [255, 255, 255, 255]);
        let one = |format: u32, w: u32, h: u32, rgba: &[u8]| {
            tpl_build(&[TextureSpec {
                name: "t",
                width: w,
                height: h,
                format,
                rgba,
            }])
        };
        use crate::formats::brlyt::tests::{Item, build as layout_build, pane};
        let white = [255i16, 255, 255, 255];
        let layout = layout_build(
            &["LogoBig.tpl", "LogoSmall.tpl", "Glow.tpl", "Filler.tpl"],
            &[
                (&[0], [0; 4], white),
                (&[1], [0; 4], white),
                (&[2], [0, 160, 255, 0], [128, 255, 255, 0]),
                (&[3], [0; 4], white),
                (&[2, 0], [0; 4], white),
            ],
            &[
                pane(
                    b"pan1",
                    "Root",
                    255,
                    (0.0, 0.0),
                    (1.0, 1.0),
                    (608.0, 456.0),
                    0,
                ),
                Item::Open,
                pane(
                    b"pic1",
                    "PicDark",
                    255,
                    (0.0, 0.0),
                    (1.0, 1.0),
                    (810.0, 456.0),
                    3,
                ),
                pane(
                    b"pic1",
                    "PicBloom",
                    255,
                    (1.0, 65.0),
                    (2.0, 2.0),
                    (576.0, 352.0),
                    2,
                ),
                pane(
                    b"pic1",
                    "PicFriend",
                    255,
                    (187.0, 123.0),
                    (1.0, 1.0),
                    (80.0, 80.0),
                    1,
                ),
                pane(
                    b"pic1",
                    "PicLogo",
                    255,
                    (0.0, 72.0),
                    (1.0, 1.0),
                    (440.0, 216.0),
                    0,
                ),
                pane(
                    b"pic1",
                    "PicShine",
                    255,
                    (0.0, 70.0),
                    (1.0, 1.0),
                    (224.0, 48.0),
                    2,
                ),
                pane(
                    b"pic1",
                    "PicTwoTextures",
                    255,
                    (0.0, 60.0),
                    (1.0, 1.0),
                    (512.0, 256.0),
                    4,
                ),
                pane(
                    b"pic1",
                    "PicMark",
                    255,
                    (88.0, 7.0),
                    (1.0, 1.0),
                    (24.0, 16.0),
                    2,
                ),
                pane(
                    b"pic1",
                    "PicNameJpJa",
                    255,
                    (0.0, -60.0),
                    (1.0, 1.0),
                    (288.0, 32.0),
                    1,
                ),
                pane(
                    b"pic1",
                    "PicFlash",
                    0,
                    (0.0, 0.0),
                    (1.0, 1.0),
                    (608.0, 456.0),
                    0,
                ),
                Item::Close,
            ],
        );
        let logo = rarc_build(
            "TitleLogo",
            &[
                ("blyt/TitleLogo.brlyt", layout),
                ("timg/LogoSmall.tpl", one(gxtex::RGBA8, 16, 16, &small)),
                ("timg/LogoBig.tpl", one(gxtex::RGBA8, 64, 32, &big)),
                ("timg/Glow.tpl", one(gxtex::I8, 32, 32, &glow)),
                ("timg/Filler.tpl", one(gxtex::I4, 8, 8, &filler)),
            ],
        );
        // Two of the interface pieces the launcher borrows.
        let corner = flat(32, 32, [255, 255, 255, 200]);
        put(
            "files/LayoutData/SelectButton.arc",
            rarc_build(
                "SelectButton",
                &[(
                    "timg/MyButtonBTypeSide.tpl",
                    one(gxtex::IA4, 32, 32, &corner),
                )],
            ),
        );
        put(
            "files/LayoutData/DPDPointer.arc",
            rarc_build(
                "DPDPointer",
                &[(
                    "timg/HandPointerPoint.tpl",
                    one(gxtex::IA4, 64, 64, &flat(64, 64, [255, 255, 255, 120])),
                )],
            ),
        );
        put(
            "files/LocalizeData/UsEnglish/LayoutData/TitleLogo.arc",
            yaz0_encode(&logo),
        );

        let far = flat(128, 128, [10, 20, 90, 255]);
        // A cloud texture: one brightness channel, half covered.
        let mut near = flat(64, 64, [120, 120, 120, 120]);
        near[..64 * 32 * 4].fill(0);
        let tiny = flat(8, 8, [255, 0, 0, 255]);
        let sky = model_build(&[
            TextureSpec {
                name: "Tiny",
                width: 8,
                height: 8,
                format: gxtex::RGBA8,
                rgba: &tiny,
            },
            TextureSpec {
                name: "Near",
                width: 64,
                height: 64,
                format: gxtex::I8,
                rgba: &near,
            },
            TextureSpec {
                name: "Far",
                width: 128,
                height: 128,
                format: gxtex::RGBA8,
                rgba: &far,
            },
        ]);
        put(
            "files/ObjectData/GalaxySky.arc",
            yaz0_encode(&rarc_build("GalaxySky", &[("GalaxySky.bdl", sky)])),
        );
        put(
            "files/ObjectData/Kinopio.arc",
            rarc_build("Kinopio", &[("Kinopio.bdl", b"not a model".to_vec())]),
        );

        let rate = 16_000.0;
        let wave = |n: usize| WaveSpec {
            samples: tone(n),
            sample_rate: rate,
            root_key: 60,
        };
        let (wsys, files) = wsys_build(&[
            // Voice clips come first in the table and must not be picked.
            (
                "Voice_0.aw",
                vec![wave(2000), wave(2400), wave(3000), wave(3600)],
            ),
            (
                "Sys_0.aw",
                vec![
                    wave(4000),
                    wave(800),
                    wave(1600),
                    wave(9000),
                    wave(2400),
                    wave(48_000),
                ],
            ),
        ]);
        let mut bank = b"AA_<".to_vec();
        bank.extend_from_slice(&wsys);
        put(
            "files/AudioRes/Info/SMR.szs",
            yaz0_encode(&rarc_build("SMR", &[("SMR.baa", bank)])),
        );
        for (name, bytes) in files {
            put(&format!("files/AudioRes/Waves/{name}"), bytes);
        }

        // Music streams: the title one, and another that must not be chosen.
        let ramp = |step: i16| -> Vec<i16> { (0..400).map(|i| i * step).collect() };
        put(
            "files/AudioRes/Stream/Test_title_strm.ast",
            crate::formats::encode::ast_build(&[ramp(3), ramp(-5)], 32_000, Some((100, 380)), 128),
        );
        put(
            "files/AudioRes/Stream/Test_boss_strm.ast",
            crate::formats::encode::ast_build(&[ramp(1)], 32_000, None, 128),
        );
        // The solid filler the game stretches for flat fills.
        put(
            "files/LayoutData/SysInfoWindow.arc",
            rarc_build(
                "SysInfoWindow",
                &[("timg/MyBase.tpl", one(gxtex::I4, 8, 8, &filler))],
            ),
        );
        // The skies of two worlds (the third is missing, so the count stops at two), the
        // file-select arrow and the menu's Luma.
        put(
            "files/LayoutData/ResultMapBG.arc",
            yaz0_encode(&rarc_build(
                "ResultMapBG",
                &[
                    (
                        "timg/MyWorldMapBG1.tpl",
                        one(gxtex::RGBA8, 16, 8, &flat(16, 8, [60, 120, 230, 255])),
                    ),
                    (
                        "timg/MyWorldMapBG2.tpl",
                        one(gxtex::RGBA8, 16, 8, &flat(16, 8, [230, 150, 60, 255])),
                    ),
                    (
                        "timg/MyWorldMapBG4.tpl",
                        one(gxtex::RGBA8, 16, 8, &flat(16, 8, [9, 9, 9, 255])),
                    ),
                ],
            )),
        );
        put(
            "files/LayoutData/MiiSelect.arc",
            rarc_build(
                "MiiSelect",
                &[(
                    "timg/MyMiiSelArrow.tpl",
                    one(gxtex::IA4, 16, 24, &flat(16, 24, [255, 255, 255, 255])),
                )],
            ),
        );
        put(
            "files/LayoutData/MiiIcon.arc",
            rarc_build(
                "MiiIcon",
                &[(
                    "timg/MyMiiTico.tpl",
                    one(gxtex::RGBA8, 32, 32, &flat(32, 32, [250, 220, 40, 255])),
                )],
            ),
        );

        let mut boot = vec![0u8; 0x60];
        boot[..6].copy_from_slice(sb4_settings::GAME_ID.as_bytes());
        put("sys/boot.bin", boot);
        put("sys/main.dol", b"x".to_vec());
        put("sys/bi2.bin", b"x".to_vec());
        // What else the game reads as it starts: a file list of the root alone (these test
        // files are not on it), the title metadata and the ticket.
        put("sys/fst.bin", [&[1u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1][..], &[0]].concat());
        put("tmd.bin", vec![0; 0x208]);
        put("ticket.bin", vec![0; 0x2A4]);
        root
    }

    #[test]
    fn look_is_found_in_a_game_shaped_folder() {
        let root = build_test_game("load");
        let game = GameDir::locate(&root).unwrap();
        let assets = load(&game, &ThemeOverrides::default());
        assert!(assets.usable(), "notes: {:?}", assets.notes);

        // Fonts: the message font for text, the menu font for titles, never the digits-only one.
        assert_eq!(
            assets.body_font.as_ref().unwrap().name,
            "messagefont26.brfnt"
        );
        assert_eq!(assets.title_font.as_ref().unwrap().name, "menufont64.brfnt");

        // Logo: assembled from the layout. The glow sits behind, the Japanese pane and the
        // invisible flash are left out, and the shine that follows the main picture is dropped.
        let logo = assets.logo.as_ref().unwrap();
        let panes: Vec<&str> = logo.pieces.iter().map(|p| p.pane.as_str()).collect();
        assert_eq!(panes, vec!["PicBloom", "PicFriend", "PicLogo", "PicMark"]);
        let main = &logo.pieces[2];
        assert_eq!((main.image.width, main.image.height), (64, 32));
        assert_eq!(
            main.image.name,
            "LocalizeData/UsEnglish/LayoutData/TitleLogo.arc:timg/LogoBig.tpl#0"
        );
        assert_eq!(&main.image.rgba[..4], &[200, 100, 50, 255]);
        assert_eq!(
            (main.x, main.y, main.width, main.height),
            (0.0, -72.0, 440.0, 216.0)
        );
        assert!(!main.glow);
        let bloom = &logo.pieces[0];
        assert!(bloom.glow);
        assert_eq!(bloom.tint, [128, 255, 255]);
        assert_eq!((bloom.width, bloom.height), (1152.0, 704.0));
        assert_eq!(
            &bloom.image.rgba[..3],
            &[255, 255, 255],
            "glows become white masks"
        );
        // The box around the solid pieces: the logo and the friend beside it.
        assert_eq!(logo.bounds, [-220.0, -180.0, 227.0, 36.0]);

        // Backdrop: the sky's star field twice (far and near), then its cloud texture as a band.
        let kinds: Vec<(u32, bool, bool)> = assets
            .backdrop
            .iter()
            .map(|l| {
                (
                    l.image.width,
                    matches!(l.kind, LayerKind::Band { .. }),
                    l.additive,
                )
            })
            .collect();
        assert_eq!(
            kinds,
            vec![(128, false, false), (128, false, true), (64, true, false)]
        );
        assert_eq!(
            assets.backdrop[0].image.name,
            "ObjectData/GalaxySky.arc:GalaxySky.bdl#2"
        );

        // Interface pieces: the button corner, the pointer, the arrow and the Luma are there;
        // the rest are not.
        assert!(assets.kit.button.is_some());
        assert!(assets.kit.pointer.is_some());
        assert!(assets.kit.panel.is_none());
        assert!(assets.kit.portrait.is_none());
        assert_eq!(
            assets.kit.count(),
            5,
            "button, pointer, solid filler, arrow and Luma"
        );
        assert!(assets.kit.filler.is_some());
        assert_eq!(
            (
                assets.kit.arrow.as_ref().unwrap().height,
                assets.kit.luma.as_ref().unwrap().width
            ),
            (24, 32)
        );

        // World skies: Worlds 1 and 2, in order; World 4 without World 3 is not reached.
        assert_eq!(assets.worlds.len(), 2);
        assert_eq!(
            assets.worlds[0].name,
            "LayoutData/ResultMapBG.arc:timg/MyWorldMapBG1.tpl#0"
        );
        assert_eq!(&assets.worlds[1].rgba[..3], &[230, 150, 60]);

        // Music: the title stream, with its loop.
        let music = assets.music.as_ref().unwrap();
        assert_eq!(music.source, "AudioRes/Stream/Test_title_strm.ast");
        assert_eq!(
            (music.rate, music.loop_start, music.loop_end),
            (32_000, 100, 380)
        );
        assert_eq!(music.samples.len(), 400 * 2);
        assert_eq!((music.samples[2], music.samples[3]), (3, -5));

        // Icon: the squarest solid logo picture, on a square.
        let (icon, side) = assets.icon().unwrap();
        assert_eq!(side, 16);
        assert_eq!(icon.len(), 16 * 16 * 4);
        assert_eq!(&icon[..4], &[9, 9, 9, 255]);

        // Sounds: from the system file, shortest for hover and longest short one for play; the
        // three-second wave is too long to be an interface sound.
        let sounds = &assets.sounds;
        assert_eq!(sounds.count(), 4);
        assert_eq!(sounds.hover.as_ref().unwrap().source, "Sys_0.aw#1");
        assert_eq!(sounds.play.as_ref().unwrap().source, "Sys_0.aw#3");
        assert_eq!(sounds.hover.as_ref().unwrap().samples.len(), 800);
        assert_eq!(sounds.hover.as_ref().unwrap().rate, 16_000.0);
        assert!(
            sounds
                .hover
                .as_ref()
                .unwrap()
                .samples
                .iter()
                .all(|s| s.abs() <= 1.0)
        );
        for sound in [&sounds.select, &sounds.back] {
            assert!(sound.as_ref().unwrap().source.starts_with("Sys_0.aw#"));
        }

        let listing = list_assets(&game, Some("sky"));
        for needle in [
            "LayoutData/Font.arc:messagefont26.brfnt",
            "ObjectData/GalaxySky.arc:GalaxySky.bdl#2   128x128",
            "Sys_0.aw   6 waves, 5 short",
            "Voice_0.aw   4 waves, 4 short",
            "Text font: LayoutData/Font.arc:messagefont26.brfnt",
        ] {
            assert!(
                listing.contains(needle),
                "missing `{needle}` in:\n{listing}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_menu_reads_the_same_fonts_logo_and_pieces_and_one_sky() {
        let root = build_test_game("menu");
        let game = GameDir::locate(&root).unwrap();
        let full = load(&game, &ThemeOverrides::default());
        let menu = load_menu(&game, &ThemeOverrides::default());
        assert!(menu.usable(), "notes: {:?}", menu.notes);
        let name = |f: &Option<BitmapFont>| f.as_ref().map(|f| f.name.clone());
        assert_eq!(name(&menu.body_font), name(&full.body_font));
        assert_eq!(name(&menu.title_font), name(&full.title_font));
        assert_eq!(name(&menu.icon_font), name(&full.icon_font));
        assert_eq!(menu.kit.count(), full.kit.count());
        assert_eq!(menu.logo.as_ref().map(|l| l.pieces.len()), full.logo.as_ref().map(|l| l.pieces.len()));
        assert_eq!(menu.worlds.len(), full.worlds.len().min(1));
        assert!(menu.backdrop.is_empty());
        assert!(menu.music.is_none() && menu.tracks.is_empty());
        // The interface sounds are the launcher's, sample for sample.
        assert_eq!(menu.sounds.count(), 4);
        let sound = |s: &Option<Sound>| s.as_ref().map(|s| (s.source.clone(), s.rate, s.samples.to_vec()));
        assert_eq!(sound(&menu.sounds.hover), sound(&full.sounds.hover));
        assert_eq!(sound(&menu.sounds.select), sound(&full.sounds.select));
        assert_eq!(sound(&menu.sounds.back), sound(&full.sounds.back));
        assert_eq!(sound(&menu.sounds.play), sound(&full.sounds.play));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn overrides_replace_the_automatic_choices() {
        let root = build_test_game("overrides");
        let game = GameDir::locate(&root).unwrap();
        let overrides = ThemeOverrides {
            body_font: Some("LayoutData/Font.arc:menufont64.brfnt".into()),
            title_font: None,
            logo: Some(
                "LocalizeData/UsEnglish/LayoutData/TitleLogo.arc:timg/LogoSmall.tpl#0".into(),
            ),
            backdrop: Some(vec!["ObjectData/GalaxySky.arc:GalaxySky.bdl#1".into()]),
            music: Some("AudioRes/Stream/Test_boss_strm.ast".into()),
            sounds: SoundOverrides {
                hover: Some("Voice_0.aw#2".into()),
                play: Some("Sys_0.aw#99".into()),
                ..SoundOverrides::default()
            },
        };
        let assets = load(&game, &overrides);
        assert_eq!(assets.body_font.as_ref().unwrap().name, "menufont64.brfnt");
        let logo = assets.logo.as_ref().unwrap();
        assert_eq!(logo.pieces.len(), 1);
        assert_eq!(logo.pieces[0].image.width, 16);
        assert_eq!(logo.bounds, [-8.0, -8.0, 8.0, 8.0]);
        assert_eq!(assets.backdrop.len(), 1);
        assert_eq!(assets.backdrop[0].image.width, 64);
        assert_eq!(
            assets.music.as_ref().unwrap().source,
            "AudioRes/Stream/Test_boss_strm.ast"
        );
        assert_eq!(assets.sounds.hover.as_ref().unwrap().source, "Voice_0.aw#2");
        // A reference that does not resolve falls back to the automatic choice.
        assert_eq!(assets.sounds.play.as_ref().unwrap().source, "Sys_0.aw#3");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_folder_without_a_font_or_the_button_piece_cannot_be_used() {
        let root = build_test_game("nobutton");
        std::fs::remove_file(root.join("files/LayoutData/SelectButton.arc")).unwrap();
        let game = GameDir::locate(&root).unwrap();
        let assets = load(&game, &ThemeOverrides::default());
        assert!(assets.body_font.is_some());
        assert!(
            !assets.usable(),
            "the controls are built from the game's button piece"
        );
        let _ = std::fs::remove_dir_all(root);

        let root = build_test_game("nomusic");
        std::fs::remove_file(root.join("files/AudioRes/Stream/Test_title_strm.ast")).unwrap();
        let game = GameDir::locate(&root).unwrap();
        let assets = load(&game, &ThemeOverrides::default());
        assert!(assets.usable());
        assert!(
            assets.music.is_none(),
            "only the title stream is used as music"
        );
        assert!(assets.notes.iter().any(|n| n.contains("No title music")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_folder_without_fonts_or_system_sounds_is_unusable_and_silent() {
        let root = build_test_game("bare");
        std::fs::remove_file(root.join("files/LayoutData/Font.arc")).unwrap();
        std::fs::remove_file(root.join("files/AudioRes/Waves/Sys_0.aw")).unwrap();
        let game = GameDir::locate(&root).unwrap();
        let assets = load(&game, &ThemeOverrides::default());
        assert!(!assets.usable());
        assert_eq!(
            assets.sounds.count(),
            0,
            "voice clips are never used as interface sounds"
        );
        assert!(assets.notes.iter().any(|n| n.contains("No usable font")));
        assert!(
            assets
                .notes
                .iter()
                .any(|n| n.contains("No interface sounds"))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn fonts_outside_the_usual_folders_are_still_found() {
        let root = build_test_game("elsewhere");
        let from = root.join("files/LayoutData/Font.arc");
        let to = root.join("files/SystemData/Fonts/GameFont.arc");
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::rename(from, to).unwrap();
        let game = GameDir::locate(&root).unwrap();
        let fonts = find_fonts(&game);
        assert_eq!(fonts.len(), 3);
        assert!(
            fonts[0]
                .reference
                .starts_with("SystemData/Fonts/GameFont.arc:")
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dump_writes_pictures_and_sounds() {
        let root = build_test_game("dump");
        let game = GameDir::locate(&root).unwrap();
        let out = root.join("dump");
        let written = dump_assets(&game, "sky", &out).unwrap();
        assert_eq!(written, 3);
        assert!(
            out.join("ObjectData_GalaxySky.arc_GalaxySky.bdl_2.png")
                .is_file()
        );
        let written = dump_assets(&game, "sys_0", &out).unwrap();
        assert_eq!(written, 6);
        assert!(out.join("Sys_0.aw_1.wav").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn overrides_parse_and_default() {
        let o: ThemeOverrides = toml::from_str(
            r#"
            body_font = "LayoutData/Font.arc:messagefont26.brfnt"
            backdrop = ["ObjectData/GalaxySky.arc:GalaxySky.bdl#0"]
            [sounds]
            hover = "Sys_0.aw#3"
            "#,
        )
        .unwrap();
        assert_eq!(
            o.body_font.as_deref(),
            Some("LayoutData/Font.arc:messagefont26.brfnt")
        );
        assert_eq!(o.backdrop.as_ref().unwrap().len(), 1);
        assert_eq!(o.sounds.hover.as_deref(), Some("Sys_0.aw#3"));
        assert_eq!(o.sounds.play, None);
        assert_eq!(
            ThemeOverrides::load(Path::new("/no/such/file.toml")),
            ThemeOverrides::default()
        );
    }

    #[test]
    fn blips_are_short_unlooped_waves() {
        let wave = |seconds: f32, looped: bool| WaveInfo {
            format: jaudio::FORMAT_PCM16,
            root_key: 60,
            sample_rate: 32000.0,
            offset: 0,
            length: (seconds * 32000.0) as u32 * 2,
            looped,
            loop_start: 0,
            loop_end: 0,
            sample_count: 0,
        };
        assert!(is_blip(&wave(0.2, false)));
        assert!(!is_blip(&wave(0.2, true)));
        assert!(!is_blip(&wave(0.01, false)));
        assert!(!is_blip(&wave(3.0, false)));
    }

    #[test]
    fn file_names_are_made_safe() {
        assert_eq!(
            safe_name("LayoutData/Font.arc:timg/a b.tpl#0"),
            "LayoutData_Font.arc_timg_a_b.tpl_0"
        );
    }
}
