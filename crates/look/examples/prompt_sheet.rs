//! Draws the button pictures the prompts make for each kind of controller on a version's own
//! picture font, one sheet of PNG per language of the game folder, and prints what the fonts
//! look like (cell size, where the Wii's pictures are and how much of their cell they fill), to
//! see them against the game's own text (a development aid; the sheets hold the game's art).
//!
//!     cargo run --release -p sb4-look --example prompt_sheet -- <the game's extracted folder> <output folder>

use sb4_look::assets::open_archive;
use sb4_look::gamefiles::GameDir;
use sb4_look::prompts::{self, Art, Bitmap, Wii};
use sb4_settings::{InputSettings, PadKind, Prompts, VrPad};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(folder), Some(out)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: prompt_sheet <the game's extracted folder> <output folder>");
        std::process::exit(2);
    };
    let Some(game) = GameDir::locate(std::path::Path::new(folder)) else {
        eprintln!("no game files in {folder}");
        std::process::exit(1);
    };
    let _ = std::fs::create_dir_all(out);
    for language in game.folders_in("LocalizeData") {
        let Some(archive) = open_archive(&game, &format!("LocalizeData/{language}/LayoutData/Font.arc")) else { continue };
        let font = |word: &str| archive.with_extension("brfnt").into_iter().find(|f| f.name().to_ascii_lowercase().contains(word));
        let (Some(pictures), Some(text)) = (font("picturefont"), font("messagefont")) else { continue };
        let (pb, tb) = (archive.bytes(pictures), archive.bytes(text));
        let (Some(pictures), Some(text)) = (sb4_formats::brfnt::decode(pb, pictures.name()), sb4_formats::brfnt::decode(tb, text.name())) else {
            println!("{language}: the fonts cannot be read");
            continue;
        };
        println!(
            "{language}: picture font cell {}x{} baseline {} line {} height {}, {} sheets; message font cell {}x{} baseline {} line {} height {}",
            pictures.cell_width,
            pictures.cell_height,
            pictures.baseline,
            pictures.line_feed,
            pictures.height,
            pictures.sheets.len(),
            text.cell_width,
            text.cell_height,
            text.baseline,
            text.line_feed,
            text.height
        );
        let Some(art) = Art::new(&pictures, &text, false) else {
            println!("  no art can be made from these fonts");
            continue;
        };
        for wii in Wii::ALL.into_iter().chain(Wii::SECOND) {
            let glyph = pictures.glyphs.get(&wii.glyph());
            let bounds = art.has(wii).then(|| art.original(wii));
            println!(
                "  {:?} glyph '{}': {} ; art {}",
                wii,
                wii.glyph(),
                glyph.map_or("missing".to_string(), |g| format!("sheet {} at {},{} width {} advance {} left {}", g.sheet, g.x, g.y, g.width, g.advance, g.left)),
                bounds.map_or("none".to_string(), |b| format!("{}x{}", b.width, b.height))
            );
        }
        // The pictures: every Wii control in a row, one row per kind of controller, each the
        // cell the game draws it from with the picture painted in it.
        let input = InputSettings::default();
        let kinds: Vec<(&str, Prompts)> = vec![
            ("wii", Prompts::Wii),
            ("xbox", Prompts::Gamepad(PadKind::Xbox)),
            ("playstation", Prompts::Gamepad(PadKind::PlayStation)),
            ("switch", Prompts::Gamepad(PadKind::Switch)),
            ("steam", Prompts::Gamepad(PadKind::Steam)),
            ("keyboard", Prompts::KeyboardMouse),
            ("vr", Prompts::Vr(VrPad::Touch)),
        ];
        let (cw, ch) = art.cell();
        let columns = Wii::ALL.len() + Wii::SECOND.len();
        let mut sheet = Bitmap { width: cw * columns as u32, height: ch * kinds.len() as u32, rgba: vec![60; (cw * columns as u32 * ch * kinds.len() as u32 * 4) as usize] };
        for (row, (_, shown)) in kinds.iter().enumerate() {
            for (column, wii) in Wii::ALL.into_iter().chain(Wii::SECOND).enumerate() {
                let symbol = if wii.is_second() { prompts::second_symbol(wii, *shown) } else { prompts::symbol(wii, *shown, &input) };
                let cell = match (shown, symbol) {
                    (Prompts::Wii, _) | (_, None) => art.has(wii).then(|| cell_of(&pictures, wii)).flatten(),
                    (_, Some(symbol)) if art.has(wii) => Some(art.cell_with(wii, symbol)),
                    _ => None,
                };
                if let Some(cell) = cell {
                    paste(&mut sheet, &cell, column as u32 * cw, row as u32 * ch);
                }
            }
        }
        let path = std::path::Path::new(out).join(format!("{language}.png"));
        write_png(&path, &sheet);
        println!("  rows {:?}; wrote {}", kinds.iter().map(|k| k.0).collect::<Vec<_>>(), path.display());
    }
}

/// The game's own cell for `wii`, cut from the picture font's first sheet that has it.
fn cell_of(font: &sb4_formats::brfnt::BitmapFont, wii: Wii) -> Option<Bitmap> {
    let glyph = font.glyphs.get(&wii.glyph())?;
    let sheet = font.sheets.get(glyph.sheet as usize)?;
    Bitmap::cut(&sheet.rgba, sheet.width, glyph.x, glyph.y, font.cell_width, font.cell_height)
}

fn paste(onto: &mut Bitmap, picture: &Bitmap, x: u32, y: u32) {
    for row in 0..picture.height.min(onto.height.saturating_sub(y)) {
        for col in 0..picture.width.min(onto.width.saturating_sub(x)) {
            let from = ((row * picture.width + col) * 4) as usize;
            let to = (((y + row) * onto.width + x + col) * 4) as usize;
            let a = picture.rgba[from + 3] as u32;
            for c in 0..3 {
                onto.rgba[to + c] = ((picture.rgba[from + c] as u32 * a + onto.rgba[to + c] as u32 * (255 - a)) / 255) as u8;
            }
            onto.rgba[to + 3] = 255;
        }
    }
}

fn write_png(path: &std::path::Path, picture: &Bitmap) {
    let file = std::fs::File::create(path).expect("the output folder can be written");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().and_then(|mut w| w.write_image_data(&picture.rgba)).expect("the picture can be written");
}
