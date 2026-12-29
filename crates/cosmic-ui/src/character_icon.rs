//! The characters' heads, for the game's own icons and for the name tags: painted from the game's
//! pictures, but for the few it has no picture of.

use std::path::Path;

use sb4_assets::archive::Archive;
use sb4_formats::tpl;
use sb4_settings::{Character, Portrait, ToadColour, YoshiColour};

use crate::coop_models::yoshi_paint;

const MII_ICONS: &str = "LayoutData/MiiIcon.arc";
const LETTERS: &str = "LayoutData/PostLetter.arc";
const WARIO: &[u8] = include_bytes!("../../../costumes/icons/wario.tga");
const WALUIGI: &[u8] = include_bytes!("../../../costumes/icons/waluigi.tga");
const DAISY: &[u8] = include_bytes!("../../../costumes/icons/daisy.tga");

/// A picture of 8-bit colours with an alpha that is not multiplied in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Icon {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 4]>,
}

/// What the icons are painted from.
pub struct Icons {
    toad: Icon,
    peach: Icon,
    rosalina: Icon,
    chimp: Icon,
    yoshi: Icon,
    wario: Icon,
    waluigi: Icon,
    daisy: Icon,
}

impl Icons {
    /// `files` is the game's `files` folder. A picture that is not there leaves its character without an icon.
    pub fn read(files: &Path) -> Icons {
        let open = |path: &str| Archive::open(std::fs::read(sb4_disc::replaced(files.join(path))).ok()?);
        let (mii, letters) = (open(MII_ICONS), open(LETTERS));
        let picture = |archive: &Option<Archive>, name: &str| archive.as_ref().and_then(|a| Icon::from_archive(a, name)).unwrap_or_default();
        Icons {
            toad: picture(&mii, "MyMiiKinopio.tpl"),
            peach: picture(&mii, "MyMiiPeach.tpl"),
            rosalina: picture(&mii, "MyMiiRosetta.tpl"),
            chimp: coloured_chimp(&picture(&letters, "MyScoreAttackLetterMark.tpl")),
            yoshi: picture(&mii, "MyMiiYoshi.tpl"),
            wario: Icon::from_tga(WARIO).unwrap_or_default(),
            waluigi: Icon::from_tga(WALUIGI).unwrap_or_default(),
            daisy: Icon::from_tga(DAISY).unwrap_or_default(),
        }
    }

    /// The Chimp's head on a flag.
    pub(crate) fn chimps(&self) -> Icon {
        self.chimp.fitted(64, 64, 2)
    }

    /// The character's icon in the size of `brothers`, the game's own icon of the brother underneath, with `margin`
    /// pixels free around it. `None` where that one is right as it is.
    pub fn paint(&self, who: Portrait, brothers: &Icon, margin: usize) -> Option<Icon> {
        let source = match who.character {
            Character::PrincessLuigi => return Some(crowned(brothers)),
            Character::Toad => &self.toad,
            Character::Peach => &self.peach,
            Character::Rosalina => &self.rosalina,
            Character::Chimp => &self.chimp,
            Character::Yoshi => &self.yoshi,
            Character::Wario => &self.wario,
            Character::Waluigi => &self.waluigi,
            Character::Daisy => &self.daisy,
            _ => return None,
        };
        if source.px.is_empty() {
            return None;
        }
        let mut icon = source.fitted(brothers.w, brothers.h, margin);
        let who = who.plain();
        if who.toad != ToadColour::Red {
            icon.repaint_red(who.toad.rgb());
        }
        if who.yoshi != YoshiColour::Green {
            icon.px.iter_mut().for_each(|px| *px = yoshi_paint(*px, who.yoshi));
        }
        Some(icon)
    }
}

impl Icon {
    pub fn from_archive(archive: &Archive, name: &str) -> Option<Icon> {
        let file = archive.find_suffix(name)?;
        let image = tpl::decode(archive.bytes(file), file.name()).into_iter().next()?;
        Some(Icon { w: image.width as usize, h: image.height as usize, px: image.rgba.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect() })
    }

    /// An uncompressed picture of 32 bits a pixel, stored from the bottom up unless it says otherwise.
    pub(crate) fn from_tga(d: &[u8]) -> Option<Icon> {
        const HEADER: usize = 18;
        const FROM_THE_TOP: u8 = 0x20;
        if d.len() < HEADER || d[2] != 2 || d[16] != 32 {
            return None;
        }
        let [w, h] = [12, 14].map(|at| usize::from(u16::from_le_bytes([d[at], d[at + 1]])));
        let pixels = d.get(HEADER + usize::from(d[0])..)?.get(..w * h * 4)?;
        let mut rows: Vec<&[u8]> = pixels.chunks_exact(w * 4).collect();
        if d[17] & FROM_THE_TOP == 0 {
            rows.reverse();
        }
        Some(Icon { w, h, px: rows.concat().chunks_exact(4).map(|p| [p[2], p[1], p[0], p[3]]).collect() })
    }

    /// As large as fits in `w` x `h`, in the middle; each pixel is the mean of what it covers.
    fn fitted(&self, w: usize, h: usize, margin: usize) -> Icon {
        let room = |across: usize, size: usize| across.saturating_sub(2 * margin) as f32 / size as f32;
        let scale = room(w, self.w).min(room(h, self.h));
        let left = (w as f32 - self.w as f32 * scale) / 2.0;
        let top = (h as f32 - self.h as f32 * scale) / 2.0;
        let mut out = Icon { w, h, px: Vec::with_capacity(w * h) };
        for y in 0..h {
            for x in 0..w {
                let from = |at: usize, edge: f32| ((at as f32 - edge) / scale, ((at + 1) as f32 - edge) / scale);
                out.px.push(self.mean(from(x, left), from(y, top)));
            }
        }
        out
    }

    fn mean(&self, across: (f32, f32), down: (f32, f32)) -> [u8; 4] {
        let cells = |(from, to): (f32, f32), size: usize| {
            let share = move |i: usize| (to.min(i as f32 + 1.0) - from.max(i as f32)).max(0.0);
            ((from.max(0.0) as usize)..(to.ceil().max(0.0) as usize).min(size)).map(move |i| (i, share(i)))
        };
        let (mut sum, mut alpha, mut covered) = ([0.0; 3], 0.0, 0.0);
        for (y, high) in cells(down, self.h) {
            for (x, wide) in cells(across, self.w) {
                let pixel = self.px[y * self.w + x];
                let solid = f32::from(pixel[3]) / 255.0 * high * wide;
                (0..3).for_each(|i| sum[i] += f32::from(pixel[i]) * solid);
                alpha += solid;
                covered += high * wide;
            }
        }
        if alpha <= 0.0 {
            return [0; 4];
        }
        let [r, g, b] = sum.map(|v| (v / alpha + 0.5) as u8);
        [r, g, b, (alpha / covered * 255.0 + 0.5) as u8]
    }

    /// Its strong reds in the colour `to`, as light as they were.
    fn repaint_red(&mut self, to: [u8; 3]) {
        const LEAST: f32 = 0.45;
        const USUAL_LIGHT: f32 = 0.86;
        for pixel in self.px.iter_mut().filter(|pixel| pixel[3] >= 8) {
            let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(|v| f32::from(v) / 255.0);
            let (most, least) = (r.max(g).max(b), r.min(g).min(b));
            let strength = if most > 0.0 { (most - least) / most } else { 0.0 };
            // A third of the way to yellow or to magenta.
            let is_red = r == most && (g - b).abs() * 3.0 <= most - least;
            if !is_red || strength < LEAST {
                continue;
            }
            let share = ((strength - LEAST) / 0.15).min(1.0);
            for (value, to) in pixel.iter_mut().zip(to) {
                let to = (f32::from(to) * most / USUAL_LIGHT).min(255.0);
                *value = (f32::from(*value) + (to - f32::from(*value)) * share) as u8;
            }
        }
    }
}

/// The Chimp's head from the grey mark on his letters: the white around it goes, the dark lines stay, and each light
/// patch gets the colour of what it is by its size and height.
fn coloured_chimp(mark: &Icon) -> Icon {
    const LIGHT: u8 = 128;
    const FUR: [f32; 3] = [150.0, 148.0, 160.0];
    const GLASSES: [f32; 3] = [140.0, 90.0, 210.0];
    const FACE: [f32; 3] = [236.0, 206.0, 170.0];
    const WHITE: [f32; 3] = [250.0; 3];
    const LINE: [f32; 3] = [40.0, 34.0, 46.0];
    let (w, h) = (mark.w, mark.h);
    let level = |i: usize| mark.px[i][0].max(mark.px[i][1]).max(mark.px[i][2]);
    let patches = patches(w, h, |i| level(i) >= LIGHT);
    let colour_of = |patch: &Patch| {
        let height = patch.rows as f32 / patch.size as f32 / h as f32;
        // Its size in a mark of 64 x 64.
        let size = patch.size * 4096 / (w * h);
        match () {
            _ if height < 0.45 => FUR,
            _ if size > 100 && height < 0.7 => GLASSES,
            _ if size >= 20 && height < 0.85 => FACE,
            _ => WHITE,
        }
    };
    let pixel = |i: usize| {
        let light = f32::from(level(i));
        let (colour, shade) = match patches.0[i] {
            Some(patch) if patches.1[patch].at_edge => return [0; 4],
            Some(patch) => (colour_of(&patches.1[patch]), light / 255.0),
            None => (LINE, 0.4 + 0.6 * light / f32::from(LIGHT)),
        };
        let [r, g, b] = colour.map(|v| (v * shade) as u8);
        [r, g, b, 255]
    };
    Icon { w, h, px: (0..w * h).map(pixel).collect() }
}

#[derive(Default)]
struct Patch {
    size: usize,
    /// The sum of its pixels' rows.
    rows: usize,
    at_edge: bool,
}

/// The connected patches of the pixels that are `inside`, and which one each pixel is in.
fn patches(w: usize, h: usize, inside: impl Fn(usize) -> bool) -> (Vec<Option<usize>>, Vec<Patch>) {
    let (mut of, mut found) = (vec![None; w * h], Vec::<Patch>::new());
    for start in 0..w * h {
        if of[start].is_some() || !inside(start) {
            continue;
        }
        let id = found.len();
        let mut patch = Patch::default();
        of[start] = Some(id);
        let mut todo = vec![start];
        while let Some(i) = todo.pop() {
            let (x, y) = (i % w, i / w);
            patch.size += 1;
            patch.rows += y;
            patch.at_edge |= x == 0 || y == 0 || x == w - 1 || y == h - 1;
            let beside = [(x + 1 < w, i + 1), (x > 0, i.wrapping_sub(1)), (y + 1 < h, i + w), (y > 0, i.wrapping_sub(w))];
            for next in beside.into_iter().filter(|b| b.0).map(|b| b.1) {
                if of[next].is_none() && inside(next) {
                    of[next] = Some(id);
                    todo.push(next);
                }
            }
        }
        found.push(patch);
    }
    (of, found)
}

/// Luigi's icon with a gold crown on his cap.
fn crowned(luigi: &Icon) -> Icon {
    /// Its outline, 0 to 1 across the icon.
    const CROWN: [(f32, f32); 7] = [(0.30, 0.30), (0.27, 0.08), (0.39, 0.19), (0.50, 0.02), (0.61, 0.19), (0.73, 0.08), (0.70, 0.30)];
    const JEWEL: [u8; 4] = [40, 120, 235, 255];
    const LINE: [u8; 4] = [110, 70, 10, 255];
    let inside = |u: f32, v: f32| {
        let edges = CROWN.iter().zip(CROWN.iter().cycle().skip(1));
        edges.filter(|((ax, ay), (bx, by))| (*ay > v) != (*by > v) && u < (bx - ax) * (v - ay) / (by - ay) + ax).count() % 2 == 1
    };
    let line = 1.5 / luigi.w.max(1) as f32;
    let mut out = luigi.clone();
    for (i, pixel) in out.px.iter_mut().enumerate() {
        let u = ((i % luigi.w) as f32 + 0.5) / luigi.w as f32;
        let v = ((i / luigi.w) as f32 + 0.5) / luigi.h as f32;
        if inside(u, v) {
            let shade = 0.85 + 0.3 * (0.30 - v);
            let gold = [(250.0 * shade) as u8, (196.0 * shade) as u8, 40, 255];
            *pixel = if (u - 0.5).hypot(v - 0.22) < 0.045 { JEWEL } else { gold };
        } else if [(-line, 0.0), (line, 0.0), (0.0, -line), (0.0, line)].iter().any(|(x, y)| inside(u + x, v + y)) {
            *pixel = LINE;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_that_come_with_the_program_read() {
        for tga in [WARIO, WALUIGI, DAISY] {
            let icon = Icon::from_tga(tga).unwrap();
            assert_eq!((icon.w, icon.h, icon.px.len()), (128, 128, 128 * 128));
            assert_eq!(icon.px[0][3], 0, "the corner is not clear");
        }
    }

    #[test]
    fn a_picture_keeps_its_shape_in_a_smaller_one() {
        let wide = Icon { w: 8, h: 4, px: vec![[200, 100, 50, 255]; 32] };
        let small = wide.fitted(4, 4, 0);
        assert_eq!(small.px[0], [0; 4]);
        assert_eq!(small.px[4 + 2], [200, 100, 50, 255]);
        assert_eq!(small.px[12], [0; 4]);
    }

    #[test]
    fn only_red_takes_toads_colour() {
        let mut icon = Icon { w: 3, h: 1, px: vec![[219, 10, 10, 255], [250, 250, 250, 255], [230, 180, 150, 255]] };
        icon.repaint_red([40, 90, 230]);
        assert_eq!(icon.px[1..], [[250, 250, 250, 255], [230, 180, 150, 255]]);
        assert!(icon.px[0][2] > 200 && icon.px[0][0] < 60, "{:?}", icon.px[0]);
    }

    #[test]
    fn the_white_around_the_chimp_is_clear() {
        let mut mark = Icon { w: 16, h: 16, px: vec![[255, 255, 255, 255]; 256] };
        for i in 0..256 {
            let (x, y) = (i % 16, i / 16);
            if (x == 3 || x == 12) && (3..=12).contains(&y) || (y == 3 || y == 12) && (3..=12).contains(&x) {
                mark.px[i] = [0, 0, 0, 255];
            }
        }
        let chimp = coloured_chimp(&mark);
        assert_eq!(chimp.px[0], [0; 4]);
        assert_eq!(chimp.px[8 * 16 + 8][3], 255);
        assert_eq!(chimp.px[8 * 16 + 3], [16, 13, 18, 255]);
    }
}
