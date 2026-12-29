//! What is seen while the game starts on a save, drawn as Cosmic Co-op draws it: a moving galaxy,
//! the logo, the characters, and a bar with tips and what is going on.

mod art;
mod crew;

use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use egui::epaint::{Galley, Mesh, PathShape, PathStroke, Vertex, WHITE_UV};
use egui::text::LayoutJob;
use egui::{Color32, FontFamily, FontId, Painter, Pos2, Rect, Shape, Stroke, TextureId, Vec2, pos2, vec2};

use sb4_settings::Character;

use crate::coop_page::Member;
use art::{Art, BODY, BOLD, Files, HALO_PIXEL, HALO_ROOM, Texture};

const NAVY_SKY: Color32 = Color32::from_rgb(11, 16, 38);
const NEBULA: Color32 = Color32::from_rgb(45, 27, 78);
const CYAN: [u8; 3] = [56, 189, 248];
const GOLD: [u8; 3] = [250, 204, 21];
const LAVENDER: [u8; 3] = [196, 181, 253];
const WHITE: [u8; 3] = [255, 255, 255];
const STATUS: Color32 = Color32::from_rgb(225, 240, 255);
const STAR_BITS: [[u8; 3]; 5] = [GOLD, CYAN, [244, 114, 182], [74, 222, 128], [167, 139, 250]];

const SOLO_TIPS: [&str; 4] = [
    "Shake or press the spin button in mid-air for a little extra height.",
    "Got a fast monitor? Set the frame rate in Settings to go above 60.",
    "Want company? Host Co-op from the main menu and share your address.",
    "Every button can be changed in Settings > Controls.",
];
const TIPS: [&str; 2] = [
    "Work together with your crew to collect Star Bits and power up the Launch Stars!",
    "Lost your friends? Look for their name tags floating above their heads.",
];
const TIP_SECONDS: f32 = 6.5;

/// Where the characters stand: from the middle, how tall, and how bright. In the order they are
/// drawn, with their place in the crew.
const SPOTS: [(usize, f32, f32, f32); 5] =
    [(3, -560.0, 290.0, 0.62), (4, 560.0, 290.0, 0.62), (1, -300.0, 350.0, 0.8), (2, 300.0, 350.0, 0.8), (0, 0.0, 460.0, 1.0)];

/// Segoe UI's height is this many times its size.
const FONT_HEIGHT: f32 = 1.33;

/// What the bar says.
pub struct Loading {
    pub status: String,
    /// 0 to 1.
    pub progress: f32,
    pub what: What,
    /// Who the player plays as.
    pub hero: Character,
}

pub enum What {
    /// The save with this name.
    Save(String),
    /// A session with so many places, and who is there.
    Session { places: usize, players: Vec<Member> },
}

pub struct LoadingScreen {
    files: Option<Receiver<Files>>,
    art: Option<Art>,
    progress: f32,
    drawn: f32,
}

impl LoadingScreen {
    /// Reads its pictures meanwhile. `game` is the game's `files` folder.
    pub fn new(game: PathBuf, pictures: PathBuf) -> LoadingScreen {
        let (done, files) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(Files::read(&game, &pictures)));
        LoadingScreen { files: Some(files), art: None, progress: 0.0, drawn: 0.0 }
    }

    /// Makes the pictures ready in `ctx`, once they are read. `wait` for them if need be.
    pub fn load(&mut self, ctx: &egui::Context, wait: bool) {
        let Some(files) = &self.files else { return };
        let read = if wait { files.recv().ok() } else { files.try_recv().ok() };
        if let Some(read) = read {
            self.art = Some(Art::new(ctx, read));
            self.files = None;
        }
    }

    /// Starts its bar from nothing.
    pub fn start(&mut self) {
        self.progress = 0.0;
    }

    pub fn draw(&mut self, ctx: &egui::Context, time: f64, loading: &Loading) {
        let Some(art) = &self.art else { return };
        let t = time as f32;
        let frames = ((t - self.drawn) * 60.0).clamp(0.0, 6.0);
        self.drawn = t;
        self.progress += (loading.progress - self.progress) * (1.0 - 0.94f32.powf(frames));

        let screen = ctx.screen_rect();
        // Laid out on a 16:9 picture 1080 high, which the sky goes past.
        let width = screen.width().min(screen.height() * 16.0 / 9.0);
        let page = Rect::from_center_size(screen.center(), vec2(width, width * 9.0 / 16.0));
        let scene = Scene { painter: ctx.layer_painter(egui::LayerId::background()), art, t, u: page.height() / 1080.0, screen, page };
        scene.sky();
        scene.shooting_star();
        scene.logo();
        scene.crew(loading.hero);
        scene.bar(loading, self.progress);
        scene.ring();
    }
}

struct Scene<'a> {
    painter: Painter,
    art: &'a Art,
    t: f32,
    /// One pixel of the layout.
    u: f32,
    screen: Rect,
    page: Rect,
}

fn tint(colour: [u8; 3], alpha: f32) -> Color32 {
    let a = alpha.clamp(0.0, 1.0);
    let [r, g, b] = colour.map(|v| (f32::from(v) * a) as u8);
    Color32::from_rgba_premultiplied(r, g, b, (a * 255.0) as u8)
}

/// A number from 0 to 1 that is always the same for `i`.
fn chance(i: i32) -> f32 {
    let mut x = (i as u32).wrapping_mul(2_654_435_761).wrapping_add(0x9E37_79B9);
    x = (x ^ (x >> 15)).wrapping_mul(2_246_822_519);
    x = (x ^ (x >> 13)).wrapping_mul(3_266_489_917);
    x ^= x >> 16;
    (x & 0xFF_FFFF) as f32 / 16_777_216.0
}

fn around(angle: f32, r: f32) -> Vec2 {
    vec2(angle.cos() * r, angle.sin() * r)
}

impl Scene<'_> {
    fn image(&self, id: TextureId, rect: Rect, uv: Rect, colour: Color32) {
        self.painter.image(id, rect, uv, colour);
    }

    fn whole(&self, texture: &Texture, rect: Rect, colour: Color32) {
        self.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), colour);
    }

    fn glow(&self, at: Pos2, rx: f32, ry: f32, colour: Color32) {
        self.whole(&self.art.glow, Rect::from_center_size(at, vec2(2.0 * rx, 2.0 * ry)), colour);
    }

    /// The corners' colours: left and right above, then left and right below.
    fn gradient(&self, rect: Rect, colours: [Color32; 4]) {
        let mut mesh = Mesh::default();
        let corners = [rect.left_top(), rect.right_top(), rect.left_bottom(), rect.right_bottom()];
        mesh.vertices.extend(corners.iter().zip(colours).map(|(&pos, color)| Vertex { pos, uv: WHITE_UV, color }));
        mesh.indices.extend([0, 1, 2, 1, 3, 2]);
        self.painter.add(mesh);
    }

    fn star(&self, at: Pos2, r: f32, inner: f32, turn: f32, colour: Color32) {
        let points: Vec<Pos2> = (0..10).map(|i| at + around(turn + i as f32 * TAU / 10.0, if i % 2 == 1 { r * inner } else { r })).collect();
        let mut mesh = Mesh::default();
        mesh.colored_vertex(at, colour);
        points.iter().for_each(|&point| mesh.colored_vertex(point, colour));
        (0..10).for_each(|i| mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 10));
        self.painter.add(mesh);
        // The mesh has hard edges.
        self.painter.add(Shape::closed_line(points, PathStroke::new(0.5 * self.u, colour)));
    }

    fn star_bit(&self, at: Pos2, r: f32, turn: f32, colour: [u8; 3], alpha: f32) {
        self.glow(at, r * 3.0, r * 3.0, tint(colour, 0.45 * alpha));
        self.star(at, r, 0.5, turn, tint(colour, alpha));
        self.painter.circle_filled(at - Vec2::splat(r * 0.15), r * 0.22, tint(WHITE, 0.8 * alpha));
    }

    fn luma(&self, at: Pos2, r: f32, t: f32) {
        self.glow(at, r * 2.6, r * 2.6, tint(GOLD, 0.55 + 0.2 * (t * 3.0).sin()));
        self.star(at, r, 0.62, -TAU / 4.0 + (t * 1.3).sin() * 0.12, Color32::from_rgb(255, 222, 89));
        self.painter.circle_filled(at + vec2(0.0, r * 0.05), r * 0.55, Color32::from_rgb(255, 233, 130));
        let eyes = Color32::from_rgb(30, 20, 10);
        for side in [-0.2, 0.2] {
            let eye = at + vec2(side * r, r * 0.02);
            if t % 3.7 < 0.12 {
                self.painter.hline(eye.x - r * 0.07..=eye.x + r * 0.07, eye.y, Stroke::new(r * 0.06, eyes));
            } else {
                self.painter.add(egui::epaint::EllipseShape::filled(eye, vec2(r * 0.07, r * 0.12), eyes));
            }
        }
    }

    /// A picture repeated over the screen, every other one mirrored so that no edge shows.
    fn tiled(&self, texture: Option<&Texture>, size: f32, moved: Vec2, colour: Color32) {
        let Some(texture) = texture.filter(|_| size >= 8.0) else { return };
        let count = |length: f32, moved: f32| (-moved / size).floor() as i32..((length - moved) / size).ceil() as i32;
        let ends = |n: i32| if n.rem_euclid(2) == 1 { (1.0, 0.0) } else { (0.0, 1.0) };
        for y in count(self.screen.height(), moved.y) {
            for x in count(self.screen.width(), moved.x) {
                let at = self.screen.min + moved + vec2(x as f32, y as f32) * size;
                let ((left, right), (top, bottom)) = (ends(x), ends(y));
                self.image(texture.id(), Rect::from_min_size(at, Vec2::splat(size)), Rect { min: pos2(left, top), max: pos2(right, bottom) }, colour);
            }
        }
    }

    fn sky(&self) {
        let (t, u, screen) = (self.t, self.u, self.screen);
        let (w, h, mid) = (screen.width(), screen.height(), screen.center());
        self.gradient(screen, [NAVY_SKY, NAVY_SKY, NEBULA, NEBULA]);
        if let Some(nebula) = &self.art.nebula {
            let side = w.max(h) * (1.35 + 0.08 * (t * 0.05).sin());
            let at = mid + vec2((t * 0.031).sin() * w * 0.05, (t * 0.023).cos() * h * 0.04 - h * 0.06);
            self.whole(nebula, Rect::from_center_size(at, Vec2::splat(side)), tint([230, 210, 255], 0.85));
        } else {
            self.glow(mid - vec2(w * 0.2, h * 0.15), w * 0.45, h * 0.35, tint([110, 60, 190], 0.45));
            self.glow(mid + vec2(w * 0.25, -h * 0.05), w * 0.4, h * 0.3, tint([40, 150, 220], 0.3));
        }
        self.tiled(self.art.far_stars.as_ref(), 1024.0 * u, vec2(t * 6.0, t * 2.0) * u, tint(WHITE, 0.8));
        self.tiled(self.art.near_stars.as_ref(), 700.0 * u, vec2(-t * 14.0, t * 5.0) * u, tint(WHITE, 0.55 + 0.25 * (t * 0.7).sin()));
        for i in 0..90 {
            let at = screen.min + vec2(chance(i) * w, chance(i + 1000) * h);
            let bright = 0.5 + 0.5 * (t * (1.0 + chance(i + 2000) * 2.5) + chance(i + 3000) * TAU).sin();
            let r = (0.8 + chance(i + 4000) * 1.8) * u * 1.4;
            let colour = match chance(i + 5000) {
                kind if kind < 0.3 => tint(GOLD, 0.3 + 0.7 * bright),
                kind if kind < 0.6 => tint(CYAN, 0.3 + 0.7 * bright),
                _ => tint(WHITE, 0.25 + 0.75 * bright),
            };
            self.painter.circle_filled(at, r, colour);
            if chance(i + 6000) < 0.15 {
                let reach = r * (3.0 + 4.0 * bright);
                self.painter.hline(at.x - reach..=at.x + reach, at.y, Stroke::new(u, colour));
                self.painter.vline(at.x, at.y - reach..=at.y + reach, Stroke::new(u, colour));
            }
        }
    }

    fn shooting_star(&self) {
        const EVERY: f32 = 5.5;
        const SECONDS: f32 = 1.1;
        let n = (self.t / EVERY).floor();
        let f = (self.t - n * EVERY) / SECONDS;
        if f >= 1.0 {
            return;
        }
        let (w, h, u) = (self.screen.width(), self.screen.height(), self.u);
        let from = self.screen.min + vec2((0.15 + chance(n as i32 + 7000) * 0.8) * w, chance(n as i32 + 8000) * 0.35 * h);
        let way = vec2(-0.33 * w, 0.18 * h);
        let alpha = (f * TAU / 2.0).sin();
        for j in 0..12 {
            let j = j as f32;
            let at = |back: f32| from + way * (f - 0.02 * back).max(0.0);
            let stroke = Stroke::new(2.5 * u * (1.0 - j / 14.0), tint(WHITE, alpha * (1.0 - j / 12.0)));
            self.painter.line_segment([at(j + 1.0), at(j)], stroke);
        }
        self.glow(from + way * f, 14.0 * u, 14.0 * u, tint(WHITE, alpha));
    }

    fn logo(&self) {
        let (t, u) = (self.t, self.u);
        let at = pos2(self.page.center().x, self.page.top() + 150.0 * u + (t * 1.4).sin() * 8.0 * u);
        self.glow(at, 420.0 * u, 190.0 * u, tint([120, 170, 255], 0.35 + 0.08 * (t * 2.0).sin()));
        if let Some(logo) = &self.art.logo {
            self.whole(logo, Rect::from_center_size(at, logo.size * (230.0 * u / logo.size.y)), Color32::WHITE);
        } else {
            let words = self.layout(BOLD, 96.0, "COSMIC CO-OP", f32::INFINITY);
            self.text(at - words.size() / 2.0, 96.0, &words, tint(GOLD, 1.0), tint([255, 120, 40], 0.35), 1.0);
        }
    }

    fn crew(&self, hero: Character) {
        let there: Vec<Character> = self.art.crew.iter().map(|figure| figure.who).collect();
        let crew = crew::line_up(hero, &there);
        let (t, u, middle) = (self.t, self.u, self.page.center().x);
        let floor = self.page.top() + 790.0 * u;
        let hero = pos2(middle, floor - 230.0 * u);
        self.glow(pos2(middle, floor - 170.0 * u), 900.0 * u, 300.0 * u, tint([150, 110, 230], 0.3));
        self.glow(hero, 520.0 * u, 420.0 * u, tint(CYAN, 0.22 + 0.06 * (t * 1.7).sin()));
        self.glow(hero, 300.0 * u, 300.0 * u, tint([200, 180, 255], 0.35));
        self.circling(hero, false);
        for (i, (who, across, tall, shade)) in SPOTS.into_iter().enumerate() {
            let Some(character) = self.art.crew.iter().find(|figure| Some(figure.who) == crew[who]) else { continue };
            let up = (t * 1.6 + i as f32 * 1.3).sin() * 10.0 + if who == 0 { 0.0 } else { 20.0 };
            let foot = pos2(middle + across * u, floor - up * u);
            let scale = tall * u / character.picture.size.y;
            let rect =
                Rect::from_min_size(foot - vec2(character.picture.size.x / 2.0, character.picture.size.y) * scale, character.picture.size * scale);
            let room = Vec2::splat((HALO_ROOM * HALO_PIXEL) as f32 * scale);
            let halo = Rect::from_min_size(rect.min - room, character.halo.size * HALO_PIXEL as f32 * scale);
            self.whole(&character.halo, halo.translate(vec2(-7.0, -6.0) * u), tint(CYAN, 0.75 * shade));
            self.whole(&character.halo, halo.translate(vec2(7.0, 2.0) * u), tint([190, 120, 255], 0.6 * shade));
            let v = (shade * 255.0) as u8;
            self.whole(&character.picture, rect, Color32::from_rgb(v, v, v.saturating_add(25)));
        }
        self.circling(hero, true);
    }

    /// The Star Bits that go round the crew, on the near or the far side of it.
    fn circling(&self, hero: Pos2, near: bool) {
        const COUNT: i32 = 14;
        let (t, u) = (self.t, self.u);
        for i in 0..COUNT {
            let n = i as f32;
            let angle = t * (0.25 + 0.1 * chance(i + 9000)) + n * TAU / COUNT as f32;
            let z = angle.sin();
            if (z > 0.0) != near {
                continue;
            }
            let across = angle.cos() * (560.0 + 160.0 * chance(i + 9100));
            let down = 60.0 + z * 70.0 + (t * 1.3 + n).sin() * 40.0 - 120.0 * chance(i + 9200);
            self.star_bit(hero + vec2(across, down) * u, (11.0 + 4.0 * z) * u, t * 1.5 + n, STAR_BITS[i as usize % STAR_BITS.len()], 0.6 + 0.4 * z);
        }
    }

    /// `height` is in the layout's pixels.
    fn layout(&self, font: &str, height: f32, text: &str, wrap: f32) -> Arc<Galley> {
        let font = FontId::new(height * self.u / FONT_HEIGHT, FontFamily::Name(font.into()));
        self.painter.layout_job(LayoutJob::simple(text.to_string(), font, Color32::PLACEHOLDER, wrap))
    }

    /// Text in a soft light, with a shadow under it.
    fn text(&self, at: Pos2, height: f32, galley: &Arc<Galley>, colour: Color32, halo: Color32, alpha: f32) {
        let r = height * self.u * 0.07;
        let draw = |moved: Vec2, colour| {
            self.painter.galley_with_override_text_color(at + moved, galley.clone(), colour);
        };
        draw(vec2(0.6, 1.4) * r, tint([4, 6, 20], alpha * 170.0 / 255.0));
        (0..8).for_each(|k| draw(around(k as f32 * TAU / 8.0, r), halo));
        draw(Vec2::ZERO, colour);
    }

    fn bar(&self, loading: &Loading, progress: f32) {
        let (u, page) = (self.u, self.page);
        let bar = Rect::from_min_max(page.min + vec2(48.0, 850.0) * u, pos2(page.right() - 348.0 * u, page.top() + 1030.0 * u));
        let round = 28.0 * u;
        for k in (1..=4).rev() {
            let out = k as f32 * 2.0 * u;
            self.painter.rect_stroke(bar.expand(out), round + out, Stroke::new(3.0 * u, tint(CYAN, 0.06)));
        }
        self.glass(bar, round);
        self.painter.rect_stroke(bar, round, Stroke::new(2.0 * u, tint([140, 200, 255], 0.85)));
        self.painter.rect_stroke(bar.shrink(3.0 * u), round - 3.0 * u, Stroke::new(u, tint(LAVENDER, 0.25)));

        let split = bar.left() + bar.width() * 0.55;
        self.luma(pos2(bar.left() + 80.0 * u, bar.center().y + (self.t * 2.2).sin() * 4.0 * u), 30.0 * u, self.t);
        self.tip(bar, split, if matches!(loading.what, What::Save(_)) { &SOLO_TIPS } else { &TIPS });
        let line = Rect::from_min_max(pos2(split - u, bar.top() + 24.0 * u), pos2(split + u, bar.bottom() - 24.0 * u));
        let (clear, full) = (tint(CYAN, 0.0), tint(CYAN, 0.8));
        self.gradient(line.with_max_y(bar.center().y), [clear, clear, full, full]);
        self.gradient(line.with_min_y(bar.center().y), [full, full, clear, clear]);

        let side = Rect::from_min_max(pos2(split + 36.0 * u, bar.top()), pos2(bar.right() - 36.0 * u, bar.bottom()));
        match &loading.what {
            What::Save(name) => self.save(side, name, &loading.status),
            What::Session { places, players } => self.session(side, &loading.status, *places, players),
        }
        let (from, to) = (bar.left() + round, bar.right() - round);
        let end = pos2(from + (to - from) * progress, bar.bottom());
        self.painter.line_segment([pos2(from, bar.bottom()), end], Stroke::new(4.0 * u, tint(CYAN, 1.0)));
        self.glow(end, 16.0 * u, 10.0 * u, tint(CYAN, 0.9));
    }

    /// The bar's ground, navy to purple.
    fn glass(&self, bar: Rect, round: f32) {
        const ALPHA: f32 = 205.0 / 255.0;
        let (u, navy, purple) = (self.u, tint([14, 22, 60], ALPHA), tint([50, 28, 86], ALPHA));
        let [left, right] = [bar.left() + round, bar.right() - round].map(|x| self.painter.round_to_pixel(x));
        for (end, colour) in [(bar.with_max_x(left), navy), (bar.with_min_x(right), purple)] {
            self.painter.with_clip_rect(end).rect_filled(bar, round, colour);
        }
        let middle = Rect::from_min_max(pos2(left, bar.top()), pos2(right, bar.bottom()));
        self.gradient(middle, [navy, purple, navy, purple]);
        let shine = Rect::from_min_max(pos2(left, bar.top() + 2.0 * u), pos2(right, bar.top() + 40.0 * u));
        self.gradient(shine, [tint(WHITE, 0.07), tint(WHITE, 0.07), Color32::TRANSPARENT, Color32::TRANSPARENT]);
    }

    fn tip(&self, bar: Rect, split: f32, tips: &[&str]) {
        const HEIGHT: f32 = 30.0;
        let (u, n) = (self.u, (self.t / TIP_SECONDS).floor());
        let f = self.t - n * TIP_SECONDS;
        let alpha = (f / 0.6).min((TIP_SECONDS - f) / 0.6).clamp(0.0, 1.0);
        let left = bar.left() + 140.0 * u;
        let label = self.layout(BOLD, HEIGHT, "TIP:", f32::INFINITY);
        let lead = self.layout(BOLD, HEIGHT, "TIP:  ", f32::INFINITY).size().x;
        let tip = self.layout(BODY, HEIGHT, tips[n as usize % tips.len()], split - 30.0 * u - left - lead);
        let top = bar.center().y - tip.size().y.max(label.size().y) / 2.0;
        self.text(pos2(left, top), HEIGHT, &label, tint(GOLD, alpha), tint(GOLD, 0.12 * alpha), alpha);
        self.text(pos2(left + lead, top), HEIGHT, &tip, tint(WHITE, alpha), tint(CYAN, 0.08 * alpha), alpha);
    }

    fn save(&self, side: Rect, name: &str, status: &str) {
        let u = self.u;
        let name = self.layout(BOLD, 34.0, name, side.width());
        let status = self.layout(BOLD, 24.0, status, side.width());
        let name_height = name.size().y.min(80.0 * u);
        let top = side.center().y - (name_height + 8.0 * u + status.size().y) / 2.0;
        self.text(pos2(side.left(), top), 34.0, &name, tint(GOLD, 1.0), tint(GOLD, 0.12), 1.0);
        self.text(pos2(side.left(), top + name_height + 8.0 * u), 24.0, &status, STATUS, tint(CYAN, 0.14), 1.0);
    }

    fn session(&self, side: Rect, status: &str, places: usize, players: &[Member]) {
        let u = self.u;
        let places = places.max(players.len());
        let count = if places > 0 { format!("[ {} / {places} Players Ready ]", players.len()) } else { "[ Waiting for the host ]".into() };
        let status = self.layout(BOLD, 30.0, status, side.width());
        let count = self.layout(BOLD, 24.0, &count, f32::INFINITY);
        let gap = 10.0 * u;
        let size = ((side.width() - gap * (places.max(1) - 1) as f32) / places.max(1) as f32).clamp(18.0 * u, 54.0 * u);
        let status_height = status.size().y.min(72.0 * u);
        let height = status_height + 4.0 * u + count.size().y + if places > 0 { 12.0 * u + size } else { 0.0 };
        let top = (side.top() + 14.0 * u).max(side.center().y - height / 2.0);
        self.text(pos2(side.left(), top), 30.0, &status, STATUS, tint(CYAN, 0.14), 1.0);
        let below = top + status_height + 4.0 * u;
        self.text(pos2(side.left(), below), 24.0, &count, tint(GOLD, 1.0), tint(GOLD, 0.12), 1.0);
        let middle = below + count.size().y + 12.0 * u + size / 2.0;
        for i in 0..places {
            let at = pos2(side.left() + size / 2.0 + i as f32 * (size + gap), middle);
            if at.x + size / 2.0 > side.right() + 1.0 {
                break;
            }
            self.place(at, size / 2.0, i, players.get(i));
        }
    }

    fn place(&self, at: Pos2, r: f32, i: usize, player: Option<&Member>) {
        let u = self.u;
        let Some(player) = player else {
            self.painter.circle_filled(at, r, tint([10, 14, 36], 140.0 / 255.0));
            self.painter.circle_stroke(at, r, Stroke::new(1.5 * u, tint(LAVENDER, 0.3 + 0.1 * (self.t * 2.0 + i as f32).sin())));
            return;
        };
        self.glow(at, r * 1.9, r * 1.9, tint(CYAN, 0.55));
        self.painter.circle_filled(at, r, Color32::from_rgb(20, 30, 70));
        if let Some(face) = self.art.faces.of(player.face) {
            let inner = r - 3.0 * u;
            let mut shape = egui::epaint::RectShape::filled(Rect::from_center_size(at, Vec2::splat(2.0 * inner)), inner, Color32::WHITE);
            shape.fill_texture_id = face.id();
            shape.uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            self.painter.add(shape);
        } else {
            let letter = self.layout(BOLD, 1.1 * r / u, player.name.get(..1).unwrap_or("?"), f32::INFINITY);
            self.painter.galley_with_override_text_color(at - letter.size() / 2.0, letter, Color32::WHITE);
        }
        self.painter.circle_stroke(at, r, Stroke::new(2.5 * u, tint(CYAN, 1.0)));
    }

    /// The turning ring at the lower right, with a Luma that jumps in it.
    fn ring(&self) {
        const HEIGHT: f32 = 38.0;
        let (t, u) = (self.t, self.u);
        let at = pos2(self.page.right() - 198.0 * u, self.page.top() + 905.0 * u);
        let r = 62.0 * u;
        let (from, to) = (t * 4.0, t * 4.0 + 4.4);
        let gold = tint(GOLD, 1.0);
        self.glow(at, r * 1.8, r * 1.8, tint(GOLD, 0.25));
        self.painter.circle_stroke(at, r, Stroke::new(4.0 * u, tint(GOLD, 0.18)));
        let arc = (0..=48).map(|i| at + around(from + (to - from) * i as f32 / 48.0, r)).collect();
        self.painter.add(PathShape::line(arc, PathStroke::new(7.0 * u, gold)));
        let (tip, out, ahead) = (at + around(to, r), around(to, 14.4 * u), around(to + TAU / 4.0, 18.0 * u));
        self.painter.add(Shape::convex_polygon(vec![tip + ahead, tip + out, tip - out], gold, Stroke::NONE));
        self.luma(at + vec2(0.0, 8.0 - (t * 3.2).sin().abs() * 22.0) * u, 26.0 * u, t + 1.1);
        let full = self.layout(BOLD, HEIGHT, "LOADING...", f32::INFINITY);
        let words = self.layout(BOLD, HEIGHT, &"LOADING..."[..7 + (t * 2.5) as usize % 4], f32::INFINITY);
        self.text(pos2(at.x - full.size().x / 2.0, at.y + r + 16.0 * u), HEIGHT, &words, Color32::from_rgb(255, 244, 200), tint(GOLD, 0.2), 1.0);
    }
}
