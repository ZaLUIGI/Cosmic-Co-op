//! The button prompts of the controller in use, put into the game's own textures.
//!
//! The game draws its buttons from a few textures: sheets of its picture font, whose glyphs its
//! message text shows, and layout pictures of single buttons. As the game uploads one of
//! those, the texture cache hands it here (`sb4_gx::texture::Replacements`) and the Wii
//! buttons on it are painted over with the pictures `sb4_look::prompts` makes for what the
//! player uses, under their bindings; the HD texture pack's copy of it is painted the same way
//! as it is loaded, from the pack's larger art. When the player picks up another device, or
//! changes a binding or the prompt setting, the textures are made again. Three glyphs of the
//! picture font no text of the game's uses are painted with the second player's A, B and shake,
//! for the messages that speak to that player (`sb4_look::messages`).
//!
//! The textures are known by the keys the HD pack knows them by, computed here from the game's
//! files, so nothing about them is stored in the program.

use sb4_formats::{brfnt, gxtex, tpl};
use sb4_gx::texture::Replacements;
use sb4_look::assets::open_archive;
use sb4_look::gamefiles::GameDir;
use sb4_look::prompts::{self, Art, Bitmap, Bounds, Wii};
use sb4_settings::{Action, Bindings, GamepadBind, InputBind, InputSettings, Prompts};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

/// One of the game's textures that shows buttons.
#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// A sheet of the picture font, `width` across: the Wii pictures on it, each with its
    /// cell's corner.
    Sheet { width: u32, cells: Vec<(Wii, u32, u32)> },
    /// A layout's picture of one button, which fills `covered` of it. A `gray` one is stored as
    /// brightness and alpha, and coloured by its layout; `shade` darkens it (a pressed button).
    Button { wii: Wii, width: u32, covered: Bounds, gray: bool, shade: f32 },
    /// A card that shows what to do with the remote, on plain `paper`.
    Card { face: Face, width: u32, paper: [u8; 3], shade: f32 },
}

/// What a card shows of the controller in use, in place of a hand holding the remote.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Face {
    /// What stands for one of the Wii's inputs (the remote itself for its spin).
    Wii(Wii),
    /// The stick pushed one way (which the stick's action names).
    Push(Action),
}

/// The layout pictures of single buttons: archive, picture, button, and how dark.
const BUTTONS: [(&str, &str, Wii, f32); 5] = [
    ("LayoutData/IconAButton.arc", "MyIconAButton00.tpl", Wii::A, 1.0),
    ("LayoutData/IconAButton.arc", "MyIconAButton01.tpl", Wii::A, 0.84),
    ("LayoutData/DPDPointer.arc", "MyPointerAButton.tpl", Wii::A, 1.0),
    ("LayoutData/Sight.arc", "MyPointerAButton.tpl", Wii::A, 1.0),
    ("LayoutData/YoshiTargetMark.arc", "MyPointerBButton.tpl", Wii::B, 1.0),
];

/// The pictures of a hand holding the Wii Remote that the game shows where it teaches what to do
/// with it: archive, picture, what is shown instead, and how dark.
const CARDS: [(&str, &str, Face, f32); 16] = [
    // The spin: shaking the remote, the middle one mid-shake.
    ("LayoutData/SpinGuidance.arc", "ImSpinGuidance7New.tpl", Face::Wii(Wii::Remote), 1.0),
    ("LayoutData/SpinGuidance.arc", "ImSpinGuidance8New.tpl", Face::Wii(Wii::Remote), 0.84),
    ("LayoutData/SpinGuidance.arc", "ImSpinGuidance9New.tpl", Face::Wii(Wii::Remote), 1.0),
    // Fluzzard, which the stick steers as the remote's tilt did: held upright, then level (let
    // go of the stick), turned left and right, the nose tipped down to dive (the stick pushed
    // forward), as the guide's animations go from one to the next.
    ("LayoutData/TiltGuidance.arc", "MyTiltGuidance1New.tpl", Face::Wii(Wii::Stick), 1.0),
    ("LayoutData/TiltGuidance.arc", "MyTiltGuidance2New.tpl", Face::Wii(Wii::Stick), 1.0),
    ("LayoutData/TiltGuidance.arc", "MyTiltGuidance3New.tpl", Face::Push(Action::StickLeft), 1.0),
    ("LayoutData/TiltGuidance.arc", "MyTiltGuidance4New.tpl", Face::Push(Action::StickRight), 1.0),
    ("LayoutData/TiltGuidance.arc", "MyTiltGuidance5New.tpl", Face::Push(Action::StickUp), 1.0),
    // The Star Ball, which the stick rolls as the remote's tilt did: tipped left, right and
    // forward from upright; upright with the thumb on A and off it (the guide to jumping
    // blinks between them); lying flat and raised upright (let go of the stick).
    ("LayoutData/BallGuidance.arc", "ImBallGuidance1New.tpl", Face::Push(Action::StickLeft), 1.0),
    ("LayoutData/BallGuidance.arc", "ImBallGuidance2New.tpl", Face::Push(Action::StickRight), 1.0),
    ("LayoutData/BallGuidance.arc", "ImBallGuidance3New.tpl", Face::Push(Action::StickUp), 1.0),
    ("LayoutData/BallGuidance.arc", "ImBallGuidance4New.tpl", Face::Wii(Wii::A), 0.84),
    ("LayoutData/BallGuidance.arc", "ImBallGuidance5New.tpl", Face::Wii(Wii::Stick), 1.0),
    ("LayoutData/BallGuidance.arc", "ImBallGuidance6New.tpl", Face::Wii(Wii::A), 1.0),
    ("LayoutData/BallGuidance.arc", "ImBallGuidance7New.tpl", Face::Wii(Wii::Stick), 1.0),
    ("LayoutData/BallGuidance.arc", "ImBallGuidance8New.tpl", Face::Wii(Wii::Stick), 1.0),
];

/// What was read from the game's files.
struct Loaded {
    targets: HashMap<u64, Target>,
    /// The art at the game's own size and, with the HD texture pack, at the pack's.
    small: Art,
    big: Option<Art>,
}

/// The prompts being shown: which buttons, the second player's (`None` with no second player),
/// and the bindings they are drawn from.
type Shown = (Prompts, Option<Prompts>, Bindings<InputBind>, Bindings<GamepadBind>);

/// What one texture is painted with: the first player's prompts, the second's, the bindings.
type Painting<'a> = (&'a Loaded, &'a Target, Prompts, Option<Prompts>, InputSettings);

pub struct PromptTextures {
    loaded: OnceLock<Option<Loaded>>,
    shown: RwLock<Shown>,
    generation: AtomicU64,
}

/// The prompt textures of this run of the game, once [`PromptTextures::start`] has made them.
static CURRENT: OnceLock<Arc<PromptTextures>> = OnceLock::new();

/// The prompt textures of this run, for the HD copies' loader.
pub(crate) fn current() -> Option<&'static Arc<PromptTextures>> {
    CURRENT.get()
}

/// Shows the buttons of the device the player is using now, under the bindings in use (see
/// `sb4_input::prompts`). Called by the window as it runs.
pub(crate) fn follow_input() {
    if let Some(textures) = CURRENT.get() {
        textures.show(sb4_input::prompts(), sb4_input::second_prompts(), &sb4_input::prompt_settings());
    }
}

impl PromptTextures {
    /// Starts reading the game's button art from its `files` folder (and the HD texture pack
    /// in `pack`, when it is shown) on a thread of its own. Until that is done, and if it
    /// cannot be done, the game's textures are left as they are.
    pub fn start(files: PathBuf, pack: Option<PathBuf>) -> Arc<PromptTextures> {
        let input = InputSettings::default();
        let this = Arc::new(PromptTextures {
            loaded: OnceLock::new(),
            shown: RwLock::new((Prompts::Wii, None, input.keyboard, input.gamepad)),
            generation: AtomicU64::new(0),
        });
        let on_thread = Arc::clone(&this);
        let spawned = std::thread::Builder::new().name("prompts".into()).spawn(move || {
            let loaded = GameDir::locate(&files).and_then(|game| Loaded::read(&game, pack.as_deref()));
            match &loaded {
                Some(l) => eprintln!(
                    "[prompts] {} of the game's textures show buttons; art at {}x",
                    l.targets.len(),
                    l.big.as_ref().map_or(1, Art::scale)
                ),
                None => eprintln!("[prompts] the game's button pictures could not be read; its own Wii prompts stay"),
            }
            if on_thread.loaded.set(loaded).is_ok() {
                on_thread.generation.fetch_add(1, Ordering::Release);
            }
        });
        if spawned.is_err() {
            eprintln!("[prompts] could not start the thread that reads the button pictures");
        }
        let _ = CURRENT.set(Arc::clone(&this));
        this
    }

    /// Shows these buttons from now on, and these for the second player, drawn from these
    /// bindings. Textures already uploaded are made again if that changes anything.
    pub fn show(&self, prompts: Prompts, second: Option<Prompts>, input: &InputSettings) {
        {
            let shown = self.shown.read().unwrap_or_else(|e| e.into_inner());
            if shown.0 == prompts && shown.1 == second && shown.2 == input.keyboard && shown.3 == input.gamepad {
                return;
            }
        }
        *self.shown.write().unwrap_or_else(|e| e.into_inner()) = (prompts, second, input.keyboard.clone(), input.gamepad.clone());
        self.generation.fetch_add(1, Ordering::Release);
    }

    fn loaded(&self) -> Option<&Loaded> {
        self.loaded.get()?.as_ref()
    }

    /// What `key`'s texture is painted with now: None while nothing is painted on it.
    fn painting_of(&self, key: u64) -> Option<Painting<'_>> {
        let loaded = self.loaded()?;
        let target = loaded.targets.get(&key)?;
        let (prompts, second, keyboard, gamepad) = self.shown.read().unwrap_or_else(|e| e.into_inner()).clone();
        (prompts != Prompts::Wii).then(|| (loaded, target, prompts, second, InputSettings { keyboard, gamepad, ..InputSettings::default() }))
    }

    /// Whether an HD copy of `key`'s texture is painted on as it is loaded, which makes it
    /// RGBA8 (see [`repaint_hd`]).
    pub(crate) fn paints(&self, key: u64) -> bool {
        self.loaded().is_some_and(|l| l.targets.contains_key(&key)) && self.painting()
    }

    /// False while the game's own pictures are shown: nothing is painted then.
    fn painting(&self) -> bool {
        self.shown.read().unwrap_or_else(|e| e.into_inner()).0 != Prompts::Wii
    }

    #[cfg(test)]
    fn of(loaded: Loaded) -> PromptTextures {
        let input = InputSettings::default();
        PromptTextures {
            loaded: OnceLock::from(Some(loaded)),
            shown: RwLock::new((Prompts::Wii, None, input.keyboard, input.gamepad)),
            generation: AtomicU64::new(1),
        }
    }
}

impl Replacements for PromptTextures {
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn replaces(&self, key: u64) -> bool {
        self.loaded().is_some_and(|l| l.targets.contains_key(&key))
    }

    fn repaint(&self, key: u64, width: u32, height: u32, levels: u32, rgba: &mut [u8]) {
        let Some((loaded, target, prompts, second, input)) = self.painting_of(key) else { return };
        let mut offset = 0usize;
        for level in 0..levels.max(1) {
            let (w, h) = ((width >> level).max(1), (height >> level).max(1));
            let size = (w * h * 4) as usize;
            let Some(pixels) = rgba.get_mut(offset..offset + size) else { return };
            loaded.paint(target, prompts, second, &input, w, h, pixels);
            offset += size;
        }
    }
}

impl Loaded {
    fn read(game: &GameDir, pack: Option<&std::path::Path>) -> Option<Loaded> {
        let mut targets = HashMap::new();
        let mut fonts: Option<(brfnt::BitmapFont, brfnt::BitmapFont)> = None;
        // The picture font of every language the game has: each its own file, mostly the same
        // sheets. The art is built from the first.
        for language in game.folders_in("LocalizeData") {
            let Some(archive) = open_archive(game, &format!("LocalizeData/{language}/LayoutData/Font.arc")) else { continue };
            let font_named = |word: &str| archive.with_extension("brfnt").into_iter().find(|f| f.name().to_ascii_lowercase().contains(word));
            let Some(file) = font_named("picturefont") else { continue };
            let bytes = archive.bytes(file);
            let (Some(keys), Some(font)) = (brfnt::sheet_keys(bytes), sb4_formats::hd::with_pack(None, || brfnt::decode(bytes, file.name())))
            else {
                continue;
            };
            for (sheet, key) in keys.into_iter().enumerate() {
                // The first player's pictures, and the second player's glyphs.
                let cells: Vec<(Wii, u32, u32)> = Wii::ALL
                    .into_iter()
                    .chain(Wii::SECOND)
                    .filter_map(|wii| font.glyphs.get(&wii.glyph()).filter(|g| g.sheet as usize == sheet).map(|g| (wii, g.x, g.y)))
                    .collect();
                if let (false, Some(s)) = (cells.is_empty(), font.sheets.get(sheet)) {
                    targets.insert(key, Target::Sheet { width: s.width, cells });
                }
            }
            if fonts.is_none() {
                // With the pack's copies of the two fonts' sheets, for the larger art.
                fonts = sb4_formats::hd::with_pack(pack, || {
                    let text = font_named("messagefont")?;
                    Some((brfnt::decode(bytes, file.name())?, brfnt::decode(archive.bytes(text), text.name())?))
                });
            }
        }
        let (pictures, text) = fonts?;
        let small = Art::new(&pictures, &text, false)?;
        let big = pack.and_then(|_| Art::new(&pictures, &text, true)).filter(|art| art.scale() > 1);

        let picture = |archive: &str, name: &str| -> Option<(u64, sb4_formats::Image)> {
            let archive = open_archive(game, archive)?;
            let bytes = archive.bytes(archive.find_suffix(name)?);
            let image = sb4_formats::hd::with_pack(None, || tpl::decode(bytes, name)).into_iter().next()?;
            Some((tpl::key(bytes)?, image))
        };
        for (archive, name, wii, shade) in BUTTONS {
            let Some((key, image)) = picture(archive, name) else { continue };
            let art = Bitmap { width: image.width, height: image.height, rgba: image.rgba };
            let Some(covered) = art.bounds() else { continue };
            let gray = matches!(image.format, gxtex::I4 | gxtex::I8 | gxtex::IA4 | gxtex::IA8);
            targets.insert(key, Target::Button { wii, width: image.width, covered, gray, shade });
        }
        for (archive, name, face, shade) in CARDS {
            let Some((key, image)) = picture(archive, name) else { continue };
            let Some(corner) = image.rgba.get(..3) else { continue };
            targets.insert(key, Target::Card { face, width: image.width, paper: [corner[0], corner[1], corner[2]], shade });
        }
        Some(Loaded { targets, small, big })
    }

    /// Paints one mip level of a texture, `w` by `h`.
    #[allow(clippy::too_many_arguments)]
    fn paint(&self, target: &Target, shown: Prompts, second: Option<Prompts>, input: &InputSettings, w: u32, h: u32, pixels: &mut [u8]) {
        let put = |pixels: &mut [u8], picture: &Bitmap, x: u32, y: u32| {
            if x >= w || y >= h || pixels.len() < (w * h * 4) as usize {
                return;
            }
            for row in 0..picture.height.min(h - y) {
                let n = picture.width.min(w.saturating_sub(x)) as usize * 4;
                let to = ((y + row) * w + x) as usize * 4;
                let from = (row * picture.width) as usize * 4;
                pixels[to..to + n].copy_from_slice(&picture.rgba[from..from + n]);
            }
        };
        // The larger art for anything larger than the game's own size.
        let art_for = |scale: f32| if scale > 1.0 { self.big.as_ref().unwrap_or(&self.small) } else { &self.small };
        match target {
            Target::Sheet { width, cells } => {
                let scale = w as f32 / *width as f32;
                let art = art_for(scale);
                let (cell_w, cell_h) = self.small.cell();
                let size = ((cell_w as f32 * scale).round() as u32, (cell_h as f32 * scale).round() as u32);
                for &(wii, x, y) in cells {
                    let symbol = match wii.is_second() {
                        // With no second player its glyphs keep the game's own art: no text
                        // shows them then.
                        true => second.and_then(|second| prompts::second_symbol(wii, second)).filter(|_| art.has(wii)),
                        false => prompts::symbol(wii, shown, input),
                    };
                    let Some(symbol) = symbol else { continue };
                    let mut cell = art.cell_with(wii, symbol);
                    if (cell.width, cell.height) != size {
                        cell = cell.resized(size.0.max(1), size.1.max(1));
                    }
                    put(pixels, &cell, (x as f32 * scale).round() as u32, (y as f32 * scale).round() as u32);
                }
            }
            Target::Button { wii, width, covered, gray, shade } => {
                let Some(symbol) = prompts::symbol(*wii, shown, input) else { return };
                let scale = w as f32 / *width as f32;
                let at = |v: u32| (v as f32 * scale).round() as u32;
                let covered = Bounds { x0: at(covered.x0), y0: at(covered.y0), x1: at(covered.x1).max(at(covered.x0) + 1), y1: at(covered.y1).max(at(covered.y0) + 1) };
                // Made from the larger art when there is any: a layout's button is drawn
                // larger than a glyph of the picture font.
                let art = self.big.as_ref().unwrap_or(&self.small);
                let mut picture = art.picture_with(symbol, w, h, covered);
                if *shade != 1.0 {
                    picture = picture.shaded(*shade);
                }
                if *gray {
                    for p in picture.rgba.chunks_exact_mut(4) {
                        let l = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).round() as u8;
                        p[..3].fill(l);
                    }
                }
                put(pixels, &picture, 0, 0);
            }
            Target::Card { face, paper, shade, .. } => {
                let symbol = match *face {
                    Face::Wii(wii) => prompts::symbol(wii, shown, input),
                    Face::Push(action) => prompts::action_symbol(action, shown, input),
                };
                let Some(symbol) = symbol else { return };
                let mut card = Bitmap { width: w, height: h, rgba: [paper[0], paper[1], paper[2], 255].repeat((w * h) as usize) };
                let art = self.big.as_ref().unwrap_or(&self.small);
                // The button in the middle, half the card across.
                let middle = Bounds { x0: w / 4, y0: h / 4, x1: (w - w / 4).max(w / 4 + 1), y1: (h - h / 4).max(h / 4 + 1) };
                let mut picture = match face {
                    Face::Push(_) => art.picture_pushed_with(symbol, w, h, middle),
                    Face::Wii(_) => art.picture_with(symbol, w, h, middle),
                };
                if *shade != 1.0 {
                    picture = picture.shaded(*shade);
                }
                card.lay(&picture, 0, 0);
                put(pixels, &card, 0, 0);
            }
        }
    }
}

/// A larger copy as it was read from a pack (the HD pack or the player's own), with the buttons
/// on it painted over if it is one of the prompt textures: decoded to RGBA for that, which
/// compressed copies are not. While the game's own pictures are shown the copy is left as it is.
/// A level at a time, each compressed level let go of once it is painted: no more than the copy
/// and its painted levels are held at once (what the loader sets aside for it).
pub fn repaint_hd(replacements: &PromptTextures, key: u64, texture: sb4_hd::community::Picture) -> sb4_hd::community::Picture {
    use sb4_hd::community::{Format, Picture as Texture};
    let Some((loaded, target, prompts, second, input)) = replacements.painting_of(key) else { return texture };
    // A level cut short leaves the copy as it is.
    let short = |level: usize| {
        let (w, h) = texture.level_dims(level);
        texture.levels[level].len() < texture.format.level_size(w, h)
    };
    if (0..texture.levels.len()).any(short) {
        return texture;
    }
    let Texture { format, width, height, levels } = texture;
    let mut painted = Vec::with_capacity(levels.len());
    for (level, data) in levels.into_iter().enumerate() {
        let (w, h) = ((width >> level).max(1), (height >> level).max(1));
        // RGBA8 as it is; a compressed level decoded (its size was looked at above).
        let one = Texture { format, width: w, height: h, levels: vec![data] };
        let mut rgba = one.into_rgba().and_then(|p| p.levels.into_iter().next()).unwrap_or_else(|| vec![0; (w * h * 4) as usize]);
        loaded.paint(target, prompts, second, &input, w, h, &mut rgba);
        painted.push(rgba);
    }
    Texture { format: Format::Rgba8, width, height, levels: painted }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_look::prompts::testing::test_fonts;
    use sb4_settings::{PadButton, PadKind};

    /// The test picture font's one sheet as the game would upload it, and prompt textures that
    /// know it under `SHEET`, a button picture under `BUTTON` and a card under `CARD`.
    const SHEET: u64 = 1;
    const BUTTON: u64 = 2;
    const CARD: u64 = 3;
    const PUSH_CARD: u64 = 4;
    const PUSH_RIGHT_CARD: u64 = 5;
    const STICK_CARD: u64 = 6;

    fn textures(hd: bool) -> (PromptTextures, Bitmap) {
        let (pictures, text) = test_fonts(hd);
        let sheet = &pictures.sheets[0];
        let cells =
            Wii::ALL.into_iter().chain(Wii::SECOND).map(|wii| (wii, pictures.glyphs[&wii.glyph()].x, pictures.glyphs[&wii.glyph()].y)).collect();
        let mut targets = HashMap::new();
        targets.insert(SHEET, Target::Sheet { width: sheet.width, cells });
        let covered = Bounds { x0: 2, y0: 2, x1: 46, y1: 46 };
        targets.insert(BUTTON, Target::Button { wii: Wii::A, width: 48, covered, gray: true, shade: 1.0 });
        targets.insert(CARD, Target::Card { face: Face::Wii(Wii::Remote), width: 64, paper: [120, 200, 240], shade: 1.0 });
        let paper = [120, 200, 240];
        targets.insert(PUSH_CARD, Target::Card { face: Face::Push(Action::StickLeft), width: 64, paper, shade: 1.0 });
        targets.insert(PUSH_RIGHT_CARD, Target::Card { face: Face::Push(Action::StickRight), width: 64, paper, shade: 1.0 });
        targets.insert(STICK_CARD, Target::Card { face: Face::Wii(Wii::Stick), width: 64, paper, shade: 1.0 });
        let small = Art::new(&pictures, &text, false).unwrap();
        let big = hd.then(|| Art::new(&pictures, &text, true).unwrap());
        let picture = Bitmap { width: sheet.width, height: sheet.height, rgba: sheet.rgba.clone() };
        (PromptTextures::of(Loaded { targets, small, big }), picture)
    }

    fn cell(picture: &Bitmap, glyph: &brfnt::Glyph, scale: u32) -> Bitmap {
        Bitmap::cut(&picture.rgba, picture.width, glyph.x * scale, glyph.y * scale, 36 * scale, 35 * scale).unwrap()
    }

    #[test]
    fn the_wii_buttons_on_a_font_sheet_are_painted_over_and_nothing_else() {
        let (textures, sheet) = textures(false);
        let (pictures, _) = test_fonts(false);
        let input = InputSettings::default();
        let paint = |textures: &PromptTextures| {
            let mut painted = sheet.clone();
            textures.repaint(SHEET, sheet.width, sheet.height, 1, &mut painted.rgba);
            painted
        };
        // With the game's own prompts nothing is touched.
        assert_eq!(paint(&textures), sheet);
        let before = textures.generation();
        textures.show(Prompts::Gamepad(PadKind::Xbox), None, &input);
        assert!(textures.generation() > before);
        let xbox = paint(&textures);
        assert_ne!(xbox, sheet);
        let a = &pictures.glyphs[&Wii::A.glyph()];
        assert_ne!(cell(&xbox, a, 1), cell(&sheet, a, 1));
        // The D-pad as a whole is the game's own picture on an Xbox pad too.
        let dpad = &pictures.glyphs[&Wii::Dpad.glyph()];
        assert_eq!(cell(&xbox, dpad, 1).bounds(), cell(&sheet, dpad, 1).bounds());
        // The lines between the cells are as they were.
        for y in 0..sheet.height {
            for x in 0..sheet.width {
                let between = x % 37 == 0 || y % 36 == 0;
                if between {
                    let i = ((y * sheet.width + x) * 4) as usize;
                    assert_eq!(xbox.rgba[i..i + 4], sheet.rgba[i..i + 4], "at {x},{y}");
                }
            }
        }
        // Another kind of pad, or another binding, is another picture, and a new generation.
        textures.show(Prompts::Gamepad(PadKind::PlayStation), None, &input);
        let playstation = paint(&textures);
        assert_ne!(cell(&playstation, a, 1), cell(&xbox, a, 1));
        let generation = textures.generation();
        textures.show(Prompts::Gamepad(PadKind::PlayStation), None, &input);
        assert_eq!(textures.generation(), generation, "shown again, nothing is made again");
        let mut rebound = input.clone();
        rebound.gamepad.assign(Action::A, GamepadBind::Button(PadButton::North));
        textures.show(Prompts::Gamepad(PadKind::PlayStation), None, &rebound);
        assert!(textures.generation() > generation);
        assert_ne!(cell(&paint(&textures), a, 1), cell(&playstation, a, 1));
        // A texture it does not know is not its to paint.
        assert!(textures.replaces(SHEET) && !textures.replaces(99));
    }

    #[test]
    fn the_second_players_glyphs_show_what_plays_that_player_or_stay_as_they_are() {
        let (textures, sheet) = textures(false);
        let (pictures, _) = test_fonts(false);
        let input = InputSettings::default();
        let paint = |textures: &PromptTextures| {
            let mut painted = sheet.clone();
            textures.repaint(SHEET, sheet.width, sheet.height, 1, &mut painted.rgba);
            painted
        };
        let a = &pictures.glyphs[&Wii::A.glyph()];
        let second = Wii::SECOND.map(|wii| &pictures.glyphs[&wii.glyph()]);
        // With no second player those glyphs keep the game's art; the first player's A is painted.
        textures.show(Prompts::Gamepad(PadKind::Xbox), None, &input);
        let alone = paint(&textures);
        assert_ne!(cell(&alone, a, 1), cell(&sheet, a, 1));
        for glyph in second {
            assert_eq!(cell(&alone, glyph, 1), cell(&sheet, glyph, 1));
        }
        // A second player on the mouse: its three buttons, each its own picture, and the first
        // player's A as it was.
        let generation = textures.generation();
        textures.show(Prompts::Gamepad(PadKind::Xbox), Some(Prompts::KeyboardMouse), &input);
        assert!(textures.generation() > generation, "the second player's prompts are part of what is shown");
        let mouse = paint(&textures);
        assert_eq!(cell(&mouse, a, 1), cell(&alone, a, 1));
        let cells = second.map(|glyph| cell(&mouse, glyph, 1));
        for (glyph, painted) in second.iter().zip(&cells) {
            assert_ne!(*painted, cell(&sheet, glyph, 1));
        }
        assert!(cells[0] != cells[1] && cells[1] != cells[2] && cells[0] != cells[2]);
        // On a PlayStation pad: Cross, which is not what the mouse showed.
        textures.show(Prompts::Gamepad(PadKind::Xbox), Some(Prompts::Gamepad(PadKind::PlayStation)), &input);
        assert_ne!(cell(&paint(&textures), second[0], 1), cells[0]);
        // The Wii's own pictures for both: nothing is painted.
        textures.show(Prompts::Wii, Some(Prompts::Wii), &input);
        assert_eq!(paint(&textures), sheet);
    }

    #[test]
    fn an_hd_copy_is_painted_from_the_larger_art_at_every_level() {
        let (textures, sheet) = textures(true);
        let (pictures, _) = test_fonts(true);
        textures.show(Prompts::KeyboardMouse, None, &InputSettings::default());
        // The pack's copy: four times the size, then half that, then the game's own size.
        let levels: Vec<Bitmap> = [4u32, 2, 1].iter().map(|k| sheet.resized(sheet.width * k, sheet.height * k)).collect();
        let copy = sb4_hd::community::Picture {
            format: sb4_hd::community::Format::Rgba8,
            width: sheet.width * 4,
            height: sheet.height * 4,
            levels: levels.iter().map(|l| l.rgba.clone()).collect(),
        };
        let painted = repaint_hd(&textures, SHEET, copy.clone());
        assert_eq!(painted.levels.iter().map(Vec::len).collect::<Vec<_>>(), copy.levels.iter().map(Vec::len).collect::<Vec<_>>());
        let a = &pictures.glyphs[&Wii::A.glyph()];
        for (level, scale) in [4u32, 2, 1].into_iter().enumerate() {
            let after = Bitmap { width: sheet.width * scale, height: sheet.height * scale, rgba: painted.levels[level].clone() };
            let b = cell(&after, a, scale).bounds().expect("the key is drawn");
            assert_ne!(cell(&after, a, scale), cell(&levels[level], a, scale), "level {level}");
            // Space is a wide key: wider than it is tall, at every level.
            assert!(b.width() > b.height(), "level {level}: {b:?}");
        }
        // The largest level is drawn from the larger art, not enlarged from the small.
        let small_art = {
            let (small, _) = super::tests::textures(false);
            small.show(Prompts::KeyboardMouse, None, &InputSettings::default());
            let mut enlarged = levels[0].clone();
            small.repaint(SHEET, enlarged.width, enlarged.height, 1, &mut enlarged.rgba);
            enlarged
        };
        let big = Bitmap { width: sheet.width * 4, height: sheet.height * 4, rgba: painted.levels[0].clone() };
        assert_ne!(cell(&big, a, 4), cell(&small_art, a, 4));
        // A copy of a texture that is not a prompt texture comes back as it was, and so does
        // every copy while the game's own pictures are shown.
        let other = repaint_hd(&textures, 99, copy.clone());
        assert_eq!(other.levels, copy.levels);
        textures.show(Prompts::Wii, None, &InputSettings::default());
        assert_eq!(repaint_hd(&textures, SHEET, copy.clone()).levels, copy.levels);
    }

    #[test]
    fn a_compressed_copy_is_painted_as_its_decoded_levels_are() {
        let (textures, sheet) = textures(true);
        textures.show(Prompts::Gamepad(PadKind::PlayStation), None, &InputSettings::default());
        let (width, height) = (sheet.width * 4, sheet.height * 4);
        let count = 32 - width.max(height).leading_zeros();
        let format = sb4_hd::community::Format::Bc1;
        // Blocks of two colours, so that the decoded levels are not all one value.
        let levels = (0..count)
            .map(|l| {
                let size = format.level_size((width >> l).max(1), (height >> l).max(1));
                (0..size / 8).flat_map(|i| [0x1f, 0x00, 0x00, 0xf8, (i % 251) as u8, 0x55, 0xaa, 0x33]).collect()
            })
            .collect();
        let copy = sb4_hd::community::Picture { format, width, height, levels };
        let decoded = copy.clone().into_rgba().unwrap();
        let painted = repaint_hd(&textures, SHEET, copy.clone());
        assert_eq!(painted.format, sb4_hd::community::Format::Rgba8);
        assert_eq!(painted.levels, repaint_hd(&textures, SHEET, decoded.clone()).levels);
        assert_ne!(painted.levels[0], decoded.levels[0], "the buttons are painted on");
        // A level cut short: the copy stays as it was read.
        let mut short = copy.clone();
        short.levels[1].pop();
        assert_eq!(repaint_hd(&textures, SHEET, short.clone()).levels, short.levels);
    }

    #[test]
    fn a_copy_with_levels_down_to_one_texel_is_painted_at_all_of_them() {
        // The pack's copies have every mip level, down to one texel.
        let (textures, sheet) = textures(true);
        textures.show(Prompts::Gamepad(PadKind::PlayStation), None, &InputSettings::default());
        for (key, width, height) in [(SHEET, sheet.width * 4, sheet.height * 4), (BUTTON, 192, 192), (CARD, 256, 256)] {
            let count = 32 - width.max(height).leading_zeros();
            let dims = |level: u32| ((width >> level).max(1), (height >> level).max(1));
            let levels: Vec<Vec<u8>> = (0..count).map(|l| vec![9u8; (dims(l).0 * dims(l).1 * 4) as usize]).collect();
            assert_eq!(dims(count - 1), (1, 1));
            let copy = sb4_hd::community::Picture { format: sb4_hd::community::Format::Rgba8, width, height, levels: levels.clone() };
            let painted = repaint_hd(&textures, key, copy);
            assert_eq!(painted.levels.iter().map(Vec::len).collect::<Vec<_>>(), levels.iter().map(Vec::len).collect::<Vec<_>>());
            assert_ne!(painted.levels[0], levels[0], "the largest level of {key} is painted");
            assert_ne!(painted.levels[2], levels[2]);
        }
        // The same through the texture cache's side, for a texture of the game's own size that
        // has smaller levels.
        let mut all = vec![9u8; (48 * 48 + 24 * 24 + 12 * 12 + 6 * 6 + 3 * 3 + 1 + 1) * 4];
        textures.repaint(BUTTON, 48, 48, 7, &mut all);
        assert!(all[..48 * 48 * 4].iter().any(|&b| b != 9));
        // Told of more levels than there are bytes for, it paints those there are and stops.
        let mut short = vec![9u8; 48 * 48 * 4];
        textures.repaint(BUTTON, 48, 48, 7, &mut short);
        assert!(short.iter().any(|&b| b != 9));
    }

    #[test]
    fn a_layouts_button_and_the_spin_card_are_whole_pictures() {
        let (textures, _) = textures(false);
        textures.show(Prompts::Gamepad(PadKind::Xbox), None, &InputSettings::default());
        let mut button = vec![7u8; 48 * 48 * 4];
        textures.repaint(BUTTON, 48, 48, 1, &mut button);
        let picture = Bitmap { width: 48, height: 48, rgba: button };
        let b = picture.bounds().unwrap();
        assert!(b.x0 >= 2 && b.y0 >= 2 && b.x1 <= 46 && b.y1 <= 46, "{b:?}");
        assert!(b.width() >= 40 || b.height() >= 40, "it fills what the game's button filled: {b:?}");
        // Stored as brightness and alpha: no colour, though an Xbox A is green.
        assert!(picture.rgba.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]));
        assert!(picture.rgba.chunks_exact(4).any(|p| p[3] == 0), "see-through around the button");
        let mut card = vec![0u8; 64 * 64 * 4];
        textures.repaint(CARD, 64, 64, 1, &mut card);
        assert!(card.chunks_exact(4).all(|p| p[3] == 255), "the card is solid");
        assert_eq!(&card[..4], &[120, 200, 240, 255]);
        assert!(card.chunks_exact(4).any(|p| p[..3] != [120, 200, 240]), "the spin's button is on it");
    }

    #[test]
    fn a_hand_card_shows_the_stick_pushed_the_way_the_hand_tilts() {
        let (textures, _) = textures(false);
        let paint = |prompts, card: u64| {
            textures.show(prompts, None, &InputSettings::default());
            let mut pixels = vec![0u8; 64 * 64 * 4];
            textures.repaint(card, 64, 64, 1, &mut pixels);
            Bitmap { width: 64, height: 64, rgba: pixels }
        };
        // What on a card is not paper.
        let ink = |card: &Bitmap| {
            let rgba = card.rgba.chunks_exact(4).flat_map(|p| if p[..3] == [120, 200, 240] { [0; 4] } else { [255; 4] }).collect();
            Bitmap { width: 64, height: 64, rgba }.bounds().unwrap()
        };
        // On a pad: the left stick whole, and with an arrow beside it that makes it wider than
        // it is tall, one way and the other.
        let xbox = Prompts::Gamepad(PadKind::Xbox);
        let (left, right, whole) = (paint(xbox, PUSH_CARD), paint(xbox, PUSH_RIGHT_CARD), paint(xbox, STICK_CARD));
        assert!(left.rgba.chunks_exact(4).all(|p| p[3] == 255), "the card is solid");
        let (l, w) = (ink(&left), ink(&whole));
        assert!(l.width() > l.height() && w.width() <= w.height() + 1, "pushed {l:?}, whole {w:?}");
        assert_ne!(left, right);
        assert_ne!(left, whole);
        // With keys: the key bound to the stick's left, another picture again.
        let keys = paint(Prompts::KeyboardMouse, PUSH_CARD);
        assert!(keys.rgba.chunks_exact(4).any(|p| p[..3] != [120, 200, 240]));
        assert_ne!(keys, left);
        // The game's own picture is left as it is.
        assert!(paint(Prompts::Wii, PUSH_CARD).rgba.iter().all(|&b| b == 0));
    }
}
