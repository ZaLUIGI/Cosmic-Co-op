//! Lays the overlay out: turns the numbers and the art into the coloured, textured rectangles
//! the shader draws. Everything is sized from the window's height, so the overlay reads the same
//! at any resolution, and nothing here touches the GPU.

use super::art::{ATLAS_SIZE, Art, Corner, FontArt, Piece};
use sb4_perf::stats::Summary;
use sb4_perf::system::Snapshot;

pub type Rgba = [u8; 4];

/// One rectangle to draw: where, which part of the atlas, and the two colours the texture's
/// brightness runs between (as the game's own materials do: dark texels take `black`, bright
/// ones take `white`, and `white`'s alpha is the opacity).
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Instance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub white: Rgba,
    pub black: Rgba,
}

const GOLD: Rgba = [255, 213, 79, 255];
const LABEL: Rgba = [222, 231, 255, 255];
const VALUE: Rgba = [255, 255, 255, 255];
const BLACK: Rgba = [0, 0, 0, 255];
/// The game's star yellow, Mario's red, the life meter's cyan and the purple of its enemies.
const YELLOW: Rgba = [255, 208, 60, 255];
const RED: Rgba = [232, 64, 52, 255];
const CYAN: Rgba = [68, 214, 232, 255];
/// The red and the purple lightened, for lettering on the dark plate.
const LIGHT_RED: Rgba = [255, 142, 124, 255];
const LIGHT_PURPLE: Rgba = [214, 182, 255, 255];

fn with_alpha(c: Rgba, a: u8) -> Rgba {
    [c[0], c[1], c[2], a]
}

/// Where the overlay may draw: the window, and the picture inside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub width: f32,
    pub height: f32,
    /// Left, top, right, bottom of the picture in the window.
    pub picture: [f32; 4],
}

/// Frame generation, as the last second shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Generation {
    /// None is set up.
    #[default]
    Off,
    /// Set up by this maker, but no picture was made in the last second (a menu has no picture
    /// from the upscaler to make one from).
    Paused(&'static str),
    /// At work: the maker, and how many pictures are shown for each the game draws.
    On(&'static str, f32),
}

impl Generation {
    /// What the developer panel says: "FSR x2", "DLSS x2", "FSR idle" or "off".
    pub fn words(self) -> String {
        match self {
            Generation::Off => "off".to_string(),
            Generation::Paused(maker) => format!("{maker} idle"),
            Generation::On(maker, times) => {
                // A whole number when it is as near as the clock's jitter makes it (1.94 is 2).
                let whole = times.round();
                if (times - whole).abs() < 0.1 { format!("{maker} x{whole:.0}") } else { format!("{maker} x{times:.1}") }
            }
        }
    }
}

/// What the overlay shows, measured. Refreshed a few times a second.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub summary: Summary,
    pub generation: Generation,
    /// Game frames a second, and per game frame the time the game thread worked and the time
    /// its hand-over waited for the renderer, in milliseconds.
    pub game_fps: f32,
    pub game_ms: f32,
    pub blocked_ms: f32,
    pub system: Snapshot,
    /// The graphics card's use, 0 to 100, and its memory: used and budget, in bytes.
    pub gpu_usage: Option<f32>,
    pub vram: Option<(u64, u64)>,
    pub internal: (u32, u32),
    /// The picture's size on screen.
    pub shown: (u32, u32),
    /// The upscaler at work, by its short name, if one is.
    pub upscaler: Option<&'static str>,
    pub msaa: u32,
    pub present: &'static str,
    pub draws: u32,
    pub triangles: u64,
}

/// Collects rectangles.
struct Quads<'a> {
    art: &'a Art,
    out: Vec<Instance>,
}

fn uv_of(p: &Piece) -> [f32; 4] {
    let s = ATLAS_SIZE as f32;
    [p.x0 / s, p.y0 / s, p.x1 / s, p.y1 / s]
}

impl<'a> Quads<'a> {
    fn new(art: &'a Art) -> Self {
        Quads { art, out: Vec::new() }
    }

    /// A flat rectangle, from the game's white fill.
    fn fill(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Rgba) {
        if x1 <= x0 || y1 <= y0 || color[3] == 0 {
            return;
        }
        let f = &self.art.filler;
        let (u, v) = ((f.x0 + f.x1) / 2.0 / ATLAS_SIZE as f32, (f.y0 + f.y1) / 2.0 / ATLAS_SIZE as f32);
        self.out.push(Instance { rect: [x0, y0, x1, y1], uv: [u, v, u, v], white: color, black: color });
    }

    fn picture(&mut self, rect: [f32; 4], piece: &Piece, white: Rgba, black: Rgba) {
        self.out.push(Instance { rect, uv: uv_of(piece), white, black });
    }

    /// A box made from a corner picture: the corner mirrored into all four, its last row and
    /// column stretched along the edges and across the middle. `corner` is the size, in window
    /// pixels, of the corner pieces.
    fn boxed(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, source: &Corner, corner: f32, white: Rgba, black: Rgba) {
        let s = ATLAS_SIZE as f32;
        let p = source.piece;
        let corner = corner.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0);
        // Texel coordinates of the corner picture: its edge at the box's rim and its last row
        // and column, sampled in the middle of the texel so the stretch is a flat colour. The
        // corners end there too, not at the picture's edge, where the atlas's next piece would
        // bleed in as a seam.
        let (ua, ub) = (p.x0 / s, (p.x1 - 0.5) / s);
        let (va, vb) = (p.y0 / s, (p.y1 - 0.5) / s);
        let (ue, ve) = (ub, vb);
        let xs = [x0, x0 + corner, x1 - corner, x1];
        let ys = [y0, y0 + corner, y1 - corner, y1];
        // For each of the 3x3 cells: its u range and v range.
        let us = [(ua, ub), (ue, ue), (ub, ua)];
        let vs = [(va, vb), (ve, ve), (vb, va)];
        for (j, v) in vs.iter().enumerate() {
            for (i, u) in us.iter().enumerate() {
                if xs[i + 1] > xs[i] && ys[j + 1] > ys[j] {
                    self.out.push(Instance { rect: [xs[i], ys[j], xs[i + 1], ys[j + 1]], uv: [u.0, v.0, u.1, v.1], white, black });
                }
            }
        }
    }
}

/// Width of `text` at `scale`, with every digit taking the room of the widest when `tabular`.
fn text_width(font: &FontArt, text: &str, scale: f32, tabular: bool) -> f32 {
    text.chars().map(|c| advance(font, c, tabular)).sum::<f32>() * scale
}

fn advance(font: &FontArt, c: char, tabular: bool) -> f32 {
    if tabular && c.is_ascii_digit() {
        return font.digit_advance;
    }
    font.glyph(c).or_else(|| font.glyph(' ')).map_or(0.0, |g| g.advance)
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Right,
}

impl Quads<'_> {
    /// Writes `text` with its cells' top at `y`, and returns its width. Positions are rounded to
    /// whole pixels so the letters stay crisp.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, font: &FontArt, text: &str, x: f32, y: f32, scale: f32, align: Align, white: Rgba, black: Rgba, tabular: bool) -> f32 {
        let width = text_width(font, text, scale, tabular);
        let start = match align {
            Align::Left => x,
            Align::Right => x - width,
        };
        let mut pen = start.round();
        let top = y.round();
        for c in text.chars() {
            let adv = advance(font, c, tabular);
            if let Some(g) = font.glyph(c) {
                if g.piece.width() > 0.0 {
                    let centred = if tabular && c.is_ascii_digit() { (font.digit_advance - g.advance) / 2.0 } else { 0.0 };
                    let gx = (pen + (g.left + centred) * scale).round();
                    self.out.push(Instance {
                        rect: [gx, top, gx + g.piece.width() * scale, top + font.cell_height * scale],
                        uv: uv_of(&g.piece),
                        white,
                        black,
                    });
                }
            }
            pen += adv * scale;
        }
        width
    }
}

/// Counts with the digits of a number grouped: 1.2M, 34k.
fn count(n: u64) -> String {
    match n {
        0..=9_999 => n.to_string(),
        10_000..=999_999 => format!("{:.0}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / (1u64 << 30) as f64)
}

fn one(v: f32) -> String {
    format!("{v:.1}")
}

fn percent(v: f32) -> String {
    format!("{v:.0}%")
}

/// The overlay's sizes: a row of text is `row` pixels tall.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    row: f32,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    /// The graph's frame: left, top, right, bottom.
    pub plot: [f32; 4],
}

/// Heights of the parts of the developer panel, in rows: it stays small, so its groups are set
/// apart by dotted rules rather than headings.
const PAD: f32 = 0.5;
const RULE: f32 = 0.5;
const GRAPH: f32 = 3.4;
const PANEL_ROWS: f32 = 2.0 * PAD + 5.0 + GRAPH + 0.3 + 2.0 + RULE + 5.0 + RULE + 2.0;
/// Panel width in rows, with the room kept at the plot's right for the reference lines' labels.
const PANEL_WIDTH: f32 = 22.5;
const PLOT_LABELS: f32 = 2.6;

impl Geometry {
    pub fn dev(view: &View) -> Geometry {
        let [px0, py0, px1, py1] = view.picture;
        let (pw, ph) = (px1 - px0, py1 - py0);
        let row = (view.height / 58.0).round().max(13.0);
        let margin = (row * 0.8).round();
        let left = px0 + margin;
        // Below the star and comet medal counters and above the lives counter, which the HUD
        // puts at the corners.
        let top = py0 + (ph * 0.24).round();
        let width = (PANEL_WIDTH * row).round().min(pw - 2.0 * margin);
        let height = (PANEL_ROWS * row).round();
        let top = top.min(py1 - margin - height).max(py0 + margin);
        let plot_top = top + (PAD + 5.0) * row;
        let inner = row * 0.7;
        Geometry {
            row,
            left,
            top,
            width,
            height,
            plot: [left + inner, plot_top.round(), left + width - inner - PLOT_LABELS * row, (plot_top + GRAPH * row).round()],
        }
    }
}

/// The frame-rate counter: gold numerals and "FPS" in the game's lettering, in the top left
/// corner: above the place the game's star counter has there, so it is small.
/// What the upscaler does, for the counters: "FSR 3.1  1280x720 to 1920x1080".
pub fn upscaling_words(info: &Info) -> Option<String> {
    let (drawn, shown) = (info.internal, info.shown);
    info.upscaler.map(|name| format!("{name}  {}x{} to {}x{}", drawn.0, drawn.1, shown.0, shown.1))
}

pub fn fps_counter(art: &Art, view: &View, fps: f32, info: &Info) -> Vec<Instance> {
    let mut q = Quads::new(art);
    let [px0, py0, _, py1] = view.picture;
    let k = (py1 - py0) / 720.0;
    let digits = &art.numbers;
    let label = &art.title;
    let ns = 0.62 * k;
    // The label is smaller than the numerals and shares their baseline.
    let ls = ns * 0.58;
    let shown = format!("{}", fps.round().clamp(0.0, 99_999.0) as u32);
    // Room for three digits, so that the label stays put between one and 999; more push it along.
    let field = shown.len().max(3) as f32 * digits.digit_advance * ns;
    let gap = 0.32 * digits.digit_advance * ns;
    let x = (px0 + 0.012 * (py1 - py0)).round();
    let y = (py0 + 0.008 * (py1 - py0)).round();
    let shadow = 1.8 * k;
    for (dx, dy, white, black) in [(shadow, shadow, [0, 0, 0, 120], [0, 0, 0, 120]), (0.0, 0.0, [255; 4], BLACK)] {
        let digits_width = text_width(digits, &shown, ns, true);
        q.text(digits, &shown, x + field - digits_width + dx, y + dy, ns, Align::Left, white, black, true);
        let base_y = y + digits.baseline * ns - label.baseline * ls;
        q.text(label, "FPS", x + field + gap + dx, base_y + dy, ls, Align::Left, white, black, false);
        // Under it, the upscaler at work and the sizes it takes the picture from and to.
        if let Some(words) = upscaling_words(info) {
            let below = y + (digits.cell_height * ns).max(1.0) + 2.0 * k;
            q.text(label, &words, x + dx, below + dy, ls * 0.8, Align::Left, white, black, true);
        }
    }
    q.out
}

/// How much of the scene the developer panel's plate hides, of 255: the game is seen through it.
const PLATE_ALPHA: u8 = 138;

/// The developer panel's text and boxes (not the graph, which changes with every frame).
pub fn dev_panel(art: &Art, view: &View, info: &Info) -> Vec<Instance> {
    let g = Geometry::dev(view);
    let mut q = Quads::new(art);
    let font = &art.body;
    let row = g.row;
    let scale = row * 0.96 / font.cell_height;
    // The panel: the game's name plate stretched, deep blue and see-through, with its outline in
    // a paler blue.
    let plate = [12, 20, 54, PLATE_ALPHA];
    q.boxed(g.left, g.top, g.left + g.width, g.top + g.height, &art.plate, row * 0.8, plate, plate);
    if let Some(outline) = &art.outline {
        let line = [150, 176, 255, 120];
        q.boxed(g.left, g.top, g.left + g.width, g.top + g.height, outline, row * 0.8, line, line);
    }
    let x0 = g.left + 0.7 * row;
    let x1 = g.left + g.width - 0.7 * row;
    let mut y = g.top + PAD * row;
    let s = &info.summary;

    // Solid lettering with a soft shadow, so it reads over whatever shows through.
    let shade = (row * 0.07).max(1.0).round();
    let write = |q: &mut Quads, text: &str, x: f32, y: f32, align: Align, color: Rgba, tabular: bool| {
        q.text(font, text, x + shade, y + shade, scale, align, [0, 0, 0, 215], [0, 0, 0, 215], tabular);
        q.text(font, text, x, y, scale, align, color, BLACK, tabular);
    };
    let half = (x1 - x0 - row) / 2.0;
    // A row of two labels and values, the values lined up on the right of each half.
    let pair = |q: &mut Quads, y: &mut f32, left: (&str, String, Rgba), right: (&str, String, Rgba)| {
        for (n, (label, value, color)) in [left, right].into_iter().enumerate() {
            let start = x0 + n as f32 * (half + row);
            write(q, label, start, *y, Align::Left, color, false);
            write(q, &value, start + half, *y, Align::Right, VALUE, true);
        }
        *y += row;
    };
    let single = |q: &mut Quads, y: &mut f32, label: &str, value: &str| {
        write(q, label, x0, *y, Align::Left, LABEL, false);
        write(q, value, x1, *y, Align::Right, VALUE, true);
        *y += row;
    };
    let rule = |q: &mut Quads, y: &mut f32| {
        let size = (row * 0.14).max(2.0).round();
        let at = (*y + (RULE * row - size) / 2.0).round();
        match &art.dot {
            Some(dot) => {
                let mut x = x0;
                while x + size <= x1 {
                    q.picture([x, at, x + size, at + size], dot, with_alpha(GOLD, 170), with_alpha(GOLD, 170));
                    x += size * 2.0;
                }
            }
            None => q.fill(x0, at, x1, at + 1.0, with_alpha(GOLD, 120)),
        }
        *y += RULE * row;
    };
    let dash = || "-".to_string();
    let ms = |v: f32| format!("{v:.1} ms");

    pair(&mut q, &mut y, ("FPS", one(s.fps_now), GOLD), ("Average", one(s.fps_average), LABEL));
    pair(&mut q, &mut y, ("1% low", one(s.low_1), LABEL), ("0.1% low", one(s.low_01), LABEL));
    pair(&mut q, &mut y, ("Frame", ms(s.ms_now), LABEL), ("Worst", ms(s.ms_worst), LABEL));
    pair(&mut q, &mut y, ("Speed", percent(info.game_fps / 60.0 * 100.0), LABEL), ("Game fps", one(info.game_fps), LABEL));
    // What the renderer draws, apart from what frame generation adds to the screen's rate.
    pair(&mut q, &mut y, ("Drawn", one(s.drawn_fps), LABEL), ("Frame gen", info.generation.words(), LABEL));
    // The graph goes here; its labels are drawn with it.
    y += (GRAPH + 0.3) * row;

    // Where a frame's time goes, in the colours of the game's own counters.
    pair(&mut q, &mut y, ("Game", ms(info.game_ms), LIGHT_RED), ("Waiting", ms(info.blocked_ms), LIGHT_PURPLE));
    pair(&mut q, &mut y, ("Render", ms(s.cpu_ms), CYAN), ("GPU", ms(s.gpu_ms), YELLOW));
    rule(&mut q, &mut y);
    // (The load a Mac tells is the whole GPU's, and no one program's; the estimate made where it
    // tells none is the game's own.)
    let gpu_load = if cfg!(target_os = "macos") && info.system.gpu_usage.is_some() { "GPU (all)" } else { "GPU" };
    pair(
        &mut q,
        &mut y,
        ("CPU", info.system.process_cpu.map_or_else(dash, percent), LABEL),
        (gpu_load, info.gpu_usage.map_or_else(dash, percent), LABEL),
    );
    let busiest = info.system.busiest_thread.as_ref().map_or_else(dash, |(share, name)| format!("{name} {share:.0}%"));
    single(&mut q, &mut y, "Busiest thread", &busiest);
    single(&mut q, &mut y, "GPU memory", &info.vram.map_or_else(dash, |(used, budget)| format!("{} / {} GB", gigabytes(used), gigabytes(budget))));
    single(&mut q, &mut y, "Game memory", &info.system.process_private.map_or_else(dash, |used| format!("{} GB", gigabytes(used))));
    let system = match (info.system.system_used, info.system.system_total) {
        (Some(used), Some(total)) => format!("{} / {} GB", gigabytes(used), gigabytes(total)),
        _ => dash(),
    };
    single(&mut q, &mut y, if cfg!(target_os = "macos") { "Mac memory" } else { "PC memory" }, &system);
    rule(&mut q, &mut y);
    match upscaling_words(info) {
        Some(words) => single(&mut q, &mut y, &words, info.present),
        None => single(&mut q, &mut y, &format!("{}x{}", info.internal.0, info.internal.1), &format!("{}x MSAA, {}", info.msaa, info.present)),
    }
    pair(&mut q, &mut y, ("Draws", count(u64::from(info.draws)), LABEL), ("Triangles", count(info.triangles), LABEL));
    q.out
}

/// The top of the graph's vertical axis: 33.3 ms, or higher (up to 100 ms) when 2% of the frames
/// were longer; the rare longer ones run off the top.
fn graph_top(frames: &[f32]) -> f32 {
    let mut sorted = frames.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let long = sorted.get(sorted.len().saturating_sub(1 + sorted.len() / 50)).copied().unwrap_or(0.0);
    let step = 1000.0f32 / 60.0;
    (step * 2.0).max((long / step).ceil() * step).min(step * 6.0)
}

/// The frame-time graph: a bar for each of the last frames, coloured by how long it took, with
/// lines at 60 frames a second and at the display's refresh interval.
pub fn dev_graph(art: &Art, view: &View, frames: &[f32], refresh_ms: Option<f32>) -> Vec<Instance> {
    let g = Geometry::dev(view);
    let mut q = Quads::new(art);
    let [x0, y0, x1, y1] = g.plot;
    let (w, h) = (x1 - x0, y1 - y0);
    q.fill(x0, y0, x1, y1, [0, 0, 0, 80]);
    let top = graph_top(frames);
    let bar = (w / 360.0).round().max(1.0);
    let shown = ((w / bar).floor() as usize).min(frames.len());
    let first = x1 - shown as f32 * bar;
    let sixty = 1000.0 / 60.0;
    for (i, &ms) in frames[frames.len() - shown..].iter().enumerate() {
        let color = if ms <= sixty * 1.12 { CYAN } else if ms <= sixty * 2.06 { YELLOW } else { RED };
        let height = ((ms / top).clamp(0.0, 1.0) * h).round().max(1.0);
        let x = first + i as f32 * bar;
        q.fill(x, y1 - height, x + bar, y1, color);
    }
    // Reference lines, dotted with the game's dot where it has one, and their labels at the right.
    let thickness = (g.row * 0.12).round().max(1.0);
    let font = &art.body;
    let scale = g.row * 0.8 / font.cell_height;
    let mut lines = vec![(sixty, [255, 255, 255, 255])];
    if let Some(r) = refresh_ms.filter(|r| (r - sixty).abs() > sixty * 0.04 && *r < top) {
        lines.push((r, [214, 176, 255, 255]));
    }
    // The labels are pushed apart where two lines are close, the upper one up.
    let label_height = font.cell_height * scale;
    let ys: Vec<f32> = lines.iter().map(|(ms, _)| (y1 - (ms / top).clamp(0.0, 1.0) * h - thickness / 2.0).round()).collect();
    let mut label_ys = ys.clone();
    if ys.len() == 2 && (ys[1] - ys[0]).abs() < label_height {
        let (upper, lower) = if ys[0] <= ys[1] { (0, 1) } else { (1, 0) };
        label_ys[upper] = ys[lower] - label_height;
    }
    for (i, (ms, color)) in lines.into_iter().enumerate() {
        let y = ys[i];
        q.fill(x0, y - 1.0, x1, y + thickness + 1.0, [0, 0, 0, 120]);
        let mut x = x0;
        while x < x1 {
            q.fill(x, y, (x + thickness * 3.0).min(x1), y + thickness, with_alpha(color, 245));
            x += thickness * 5.0;
        }
        q.text(font, &one(ms), x1 + g.row * 0.35, label_ys[i] + thickness / 2.0 - label_height / 2.0, scale, Align::Left, color, BLACK, true);
    }
    // The top of the axis, so the height of a bar can be read in milliseconds.
    q.text(font, &format!("{top:.0} ms"), x0 + g.row * 0.3, y0 + g.row * 0.1, scale, Align::Left, [255, 255, 255, 200], BLACK, true);
    q.out
}

#[cfg(test)]
mod tests {
    use super::super::art::GlyphArt;
    use super::*;

    /// Art with plausible measures, for layout tests that need no game files.
    pub(crate) fn fake_art() -> Art {
        let font = |cell: f32, advance: f32, chars: &str| {
            let mut f = FontArt { cell_height: cell, baseline: cell * 0.8, digit_advance: advance, ..FontArt::default() };
            for c in chars.chars() {
                let piece = Piece { x0: 8.0, y0: 8.0, x1: 8.0 + advance, y1: 8.0 + cell };
                f.glyphs.insert(c, GlyphArt { piece, left: 0.0, advance: if c == ' ' { advance / 2.0 } else { advance } });
            }
            f
        };
        let all = " ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789.,:;%()/-+x*<>\u{b0}\u{d7}";
        let square = Piece { x0: 100.0, y0: 100.0, x1: 116.0, y1: 116.0 };
        Art {
            mips: Vec::new(),
            body: font(32.0, 17.0, all),
            numbers: font(34.0, 26.0, "0123456789+ "),
            title: font(48.0, 38.0, "FPS "),
            filler: Piece { x0: 200.0, y0: 200.0, x1: 208.0, y1: 208.0 },
            plate: Corner { piece: square },
            outline: Some(Corner { piece: square }),
            dot: Some(Piece { x0: 300.0, y0: 300.0, x1: 308.0, y1: 308.0 }),
        }
    }

    fn info() -> Info {
        Info {
            summary: Summary {
                frames: 800,
                fps_now: 1234.5,
                fps_average: 1234.5,
                drawn_fps: 1234.5,
                generated_share: 0.5,
                low_1: 1000.0,
                low_01: 999.9,
                ms_now: 123.4,
                ms_average: 100.0,
                ms_worst: 999.9,
                cpu_ms: 99.9,
                wait_ms: 8.0,
                gpu_ms: 99.9,
            },
            generation: Generation::Paused("DLSS"),
            game_fps: 59.9,
            game_ms: 99.9,
            blocked_ms: 99.9,
            system: Snapshot {
                process_cpu: Some(100.0),
                busiest_thread: Some((100.0, "guest-main-long".into())),
                process_private: Some(200 << 30),
                process_working_set: Some(100 << 30),
                system_used: Some(100 << 30),
                system_total: Some(200 << 30),
                gpu_usage: None,
            },
            gpu_usage: Some(100.0),
            vram: Some((24 << 30, 24 << 30)),
            internal: (3440, 1440),
            shown: (3440, 1440),
            upscaler: None,
            msaa: 8,
            present: "Immediate",
            draws: 99_999,
            triangles: 99_999_999,
        }
    }

    fn view(w: f32, h: f32) -> View {
        View { width: w, height: h, picture: [0.0, 0.0, w, h] }
    }

    fn inside(i: &Instance, [x0, y0, x1, y1]: [f32; 4]) -> bool {
        i.rect[0] >= x0 - 0.5 && i.rect[1] >= y0 - 0.5 && i.rect[2] <= x1 + 0.5 && i.rect[3] <= y1 + 0.5
    }

    #[test]
    fn the_panel_holds_everything_at_both_sizes() {
        let art = fake_art();
        for (w, h) in [(1280.0, 720.0), (3440.0, 1440.0), (960.0, 540.0), (1920.0, 1080.0), (800.0, 600.0)] {
            let v = view(w, h);
            let g = Geometry::dev(&v);
            let panel = [g.left, g.top, g.left + g.width, g.top + g.height];
            assert!(panel[2] < w && panel[3] <= h && panel[0] >= 0.0 && panel[1] >= 0.0, "{w}x{h}: {panel:?}");
            let text = dev_panel(&art, &v, &info());
            assert!(!text.is_empty());
            for i in &text {
                assert!(inside(i, panel), "{w}x{h}: {i:?} leaves {panel:?}");
            }
            let graph = dev_graph(&art, &v, &vec![1000.0; 2000], Some(5.7));
            for i in &graph {
                // Labels sit to the right of the plot, still inside the panel.
                assert!(inside(i, panel), "{w}x{h}: graph {i:?} leaves {panel:?}");
            }
        }
    }

    #[test]
    fn the_panel_leaves_the_huds_corners_free_at_widescreen_and_standard_sizes() {
        for (w, h) in [(1280.0, 720.0), (3440.0, 1440.0)] {
            let g = Geometry::dev(&view(w, h));
            // The star counter takes the top left and the lives the bottom left.
            assert!(g.top >= h * 0.22, "{w}x{h}: panel top {}", g.top);
            assert!(g.top + g.height <= h * 0.84, "{w}x{h}: panel bottom {}", g.top + g.height);
        }
    }

    #[test]
    fn the_panel_is_small_and_seen_through() {
        for (w, h) in [(1280.0, 720.0), (1920.0, 1080.0), (3440.0, 1440.0)] {
            let g = Geometry::dev(&view(w, h));
            assert!(g.width <= w * 0.25 && g.height <= h * 0.38, "{w}x{h}: {} by {}", g.width, g.height);
        }
        let art = fake_art();
        let plate = dev_panel(&art, &view(3440.0, 1440.0), &info())[0];
        assert!(plate.white[3] < 145 && plate.black[3] < 145);
    }

    #[test]
    fn numbers_do_not_change_the_layout() {
        let art = fake_art();
        let v = view(1280.0, 720.0);
        let mut a = info();
        let mut b = info();
        a.summary.fps_now = 8.0;
        b.summary.fps_now = 888.8;
        let (qa, qb) = (dev_panel(&art, &v, &a), dev_panel(&art, &v, &b));
        // The same number of rectangles but for the digits; a value's right edge stays put.
        let right = |q: &[Instance]| q.iter().map(|i| i.rect[2]).fold(0.0f32, f32::max);
        assert_eq!(right(&qa), right(&qb));
        let widths = |s: &str| text_width(&art.body, s, 1.0, true);
        assert_eq!(widths("1.1"), widths("8.8"));
        assert_eq!(widths("111.1"), widths("888.8"));
    }

    #[test]
    fn the_fps_counter_sits_in_the_top_left_corner_and_keeps_its_place() {
        let art = fake_art();
        for (w, h) in [(1280.0, 720.0), (3440.0, 1440.0)] {
            let v = view(w, h);
            let mut spans = Vec::new();
            for fps in [7.0, 60.0, 175.0, 1234.0] {
                let q = fps_counter(&art, &v, fps, &info());
                let x1 = q.iter().map(|i| i.rect[2]).fold(0.0f32, f32::max);
                let label_right = q.iter().filter(|i| i.white == [255; 4] || i.white[3] == 255).map(|i| i.rect[2]).fold(0.0f32, f32::max);
                spans.push((x1, label_right));
                assert!(q.iter().all(|i| i.rect[1] >= 0.0 && i.rect[3] < h * 0.1), "{w}x{h}: {fps}");
                assert!(q.iter().all(|i| i.rect[0] >= 0.0 && i.rect[2] < w * 0.2), "{w}x{h}: {fps}");
            }
            assert!(spans[..3].windows(2).all(|p| p[0] == p[1]), "the label moves with the number: {spans:?}");
            assert!(spans[3] > spans[2], "a fourth digit has room of its own: {spans:?}");
        }
    }

    #[test]
    fn the_counters_say_what_the_upscaler_takes_the_picture_from_and_to() {
        let mut i = info();
        assert_eq!(upscaling_words(&i), None);
        (i.upscaler, i.internal, i.shown) = (Some("FSR 3.1"), (1280, 720), (1920, 1080));
        assert_eq!(upscaling_words(&i).as_deref(), Some("FSR 3.1  1280x720 to 1920x1080"));
        let art = fake_art();
        let v = view(1920.0, 1080.0);
        let with = fps_counter(&art, &v, 60.0, &i);
        assert!(with.len() > fps_counter(&art, &v, 60.0, &info()).len(), "a line under the number");
        assert!(with.iter().all(|q| q.rect[3] < 1080.0 * 0.1), "still in the corner");
    }

    #[test]
    fn frame_generation_is_named_plainly() {
        assert_eq!(Generation::Off.words(), "off");
        assert_eq!(Generation::On("FSR", 2.0).words(), "FSR x2");
        assert_eq!(Generation::On("DLSS", 1.98).words(), "DLSS x2");
        assert_eq!(Generation::On("FSR", 1.94).words(), "FSR x2");
        assert_eq!(Generation::On("DLSS", 3.0).words(), "DLSS x3");
        // Part of the time paused: shown with a tenth, as it is.
        assert_eq!(Generation::On("FSR", 1.5).words(), "FSR x1.5");
        assert_eq!(Generation::Paused("FSR").words(), "FSR idle");
    }

    #[test]
    fn the_panel_says_what_is_drawn_and_what_makes_the_rest() {
        let art = fake_art();
        let v = view(1280.0, 720.0);
        let mut a = info();
        a.generation = Generation::On("FSR", 2.0);
        // The panel has one row more than without them, and the graph moved down by it.
        let rows = dev_panel(&art, &v, &a).len();
        let mut b = a.clone();
        b.generation = Generation::Off;
        assert!(rows > dev_panel(&art, &v, &b).len(), "\"FSR x2\" has more letters than \"off\"");
        let g = Geometry::dev(&v);
        assert!(g.plot[1] > g.top + 5.0 * (v.height / 58.0).round().max(13.0), "the graph starts under five rows");
    }

    #[test]
    fn graph_axis_grows_for_long_frames() {
        assert_eq!(graph_top(&[5.0, 6.0]), 1000.0 / 30.0);
        assert!((graph_top(&[5.0, 40.0]) - 50.0).abs() < 0.01);
        assert!((graph_top(&[500.0]) - 100.0).abs() < 0.01);
        // One spike in a hundred frames runs off the top instead of squashing the rest.
        let mut frames = vec![6.0; 100];
        frames[40] = 400.0;
        assert_eq!(graph_top(&frames), 1000.0 / 30.0);
    }
}
