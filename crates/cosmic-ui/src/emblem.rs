//! The letter on a cap: the old one is painted out with the white it is on, and another drawn there.

use sb4_formats::gxtex;

use crate::cmpr::cmpr_repaint;

type Px = [u8; 4];

/// A letter as lines, each point from -1 to 1 across and down the white oval. `width` is that of the pen, in half the oval's height.
pub struct Glyph {
    pub lines: &'static [[f32; 2]],
    pub width: f32,
}

pub const W: Glyph = Glyph { lines: &[[-0.62, -0.48], [-0.32, 0.5], [0.0, -0.12], [0.32, 0.5], [0.62, -0.48]], width: 0.30 };
/// Luigi's.
pub const L: Glyph = Glyph { lines: &[[-0.30, -0.55], [-0.30, 0.50], [0.42, 0.50]], width: 0.32 };
/// Waluigi's L, upside down.
pub const GAMMA: Glyph = Glyph { lines: &[[-0.38, 0.58], [-0.38, -0.48], [0.48, -0.48]], width: 0.32 };

/// The oval a letter is on, in pixels: its middle and its half width and height.
#[derive(Clone, Copy, Debug)]
pub struct Oval {
    pub middle: [f32; 2],
    pub half: [f32; 2],
}

impl Oval {
    /// How far out a pixel is: 1 at the edge.
    pub fn out(&self, x: usize, y: usize) -> f32 {
        ((x as f32 + 0.5 - self.middle[0]) / self.half[0]).hypot((y as f32 + 0.5 - self.middle[1]) / self.half[1])
    }

    fn point(&self, at: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| self.middle[i] + at[i] * self.half[i])
    }

    /// The largest patch of white in a picture that is not most of it.
    fn find(pixels: &[Px], (width, height): (usize, usize)) -> Option<Oval> {
        let mut seen = vec![false; pixels.len()];
        let mut best: Option<(usize, Oval)> = None;
        for start in 0..pixels.len() {
            if seen[start] || !is_white(pixels[start]) {
                continue;
            }
            let (count, [x0, x1, y0, y1]) = patch(pixels, width, start, &mut seen);
            let (across, down) = (x1 - x0 + 1, y1 - y0 + 1);
            let fits = across * 2 <= width && down * 4 <= height * 3 && across >= 12 && down >= 12;
            if fits && count >= 64 && best.is_none_or(|(most, _)| count > most) {
                let oval = Oval { middle: [(x0 + x1 + 1) as f32 / 2.0, (y0 + y1 + 1) as f32 / 2.0], half: [across as f32 / 2.0, down as f32 / 2.0] };
                best = Some((count, oval));
            }
        }
        best.map(|(_, oval)| oval)
    }
}

/// The white pixels joined to `start`: how many, and the first and last column and row.
fn patch(pixels: &[Px], width: usize, start: usize, seen: &mut [bool]) -> (usize, [usize; 4]) {
    let mut stack = vec![start];
    seen[start] = true;
    let mut count = 0;
    let mut bounds = [usize::MAX, 0, usize::MAX, 0];
    while let Some(at) = stack.pop() {
        count += 1;
        let (x, y) = (at % width, at / width);
        bounds = [bounds[0].min(x), bounds[1].max(x), bounds[2].min(y), bounds[3].max(y)];
        let beside = [(x > 0).then(|| at - 1), (x + 1 < width).then(|| at + 1), at.checked_sub(width), Some(at + width)];
        for next in beside.into_iter().flatten().filter(|&next| next < pixels.len()) {
            if !seen[next] && is_white(pixels[next]) {
                seen[next] = true;
                stack.push(next);
            }
        }
    }
    (count, bounds)
}

fn is_white([r, g, b, _]: Px) -> bool {
    let (low, high) = (r.min(g).min(b), r.max(g).max(b));
    low > 180 && high - low < 45
}

pub(crate) fn distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    along(p, a, b).0
}

/// How far `p` is from the line from `a` to `b`, and where on it the nearest point is, from 0 to 1.
pub(crate) fn along(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> (f32, f32) {
    let (vx, vy) = (b[0] - a[0], b[1] - a[1]);
    let t = (((p[0] - a[0]) * vx + (p[1] - a[1]) * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    ((p[0] - a[0] - vx * t).hypot(p[1] - a[1] - vy * t), t)
}

pub(crate) fn mix(from: Px, to: [u8; 3], share: f32) -> Px {
    let part = |i: usize| (f32::from(from[i]) + (f32::from(to[i]) - f32::from(from[i])) * share).round() as u8;
    [part(0), part(1), part(2), from[3]]
}

/// Changes the letter on a cap's texture; `outline` goes around it. Gives the oval it is on, or none if there is none.
pub fn draw(data: &mut [u8], size: (usize, usize), glyph: &Glyph, ink: [u8; 3], outline: Option<[u8; 3]>) -> Option<Oval> {
    let pixels = decoded(data, size)?;
    let oval = Oval::find(&pixels, size)?;
    draw_in(data, size, oval, Some(glyph), ink, outline);
    Some(oval)
}

fn decoded(data: &[u8], (width, height): (usize, usize)) -> Option<Vec<Px>> {
    let rgba = gxtex::decode(gxtex::CMPR, width as u32, height as u32, data, None)?;
    Some(rgba.chunks_exact(4).map(|px| px.try_into().unwrap()).collect())
}

/// Paints out the letter in `oval` and draws `glyph` there, if any.
pub fn draw_in(data: &mut [u8], (width, height): (usize, usize), oval: Oval, glyph: Option<&Glyph>, ink: [u8; 3], outline: Option<[u8; 3]>) {
    let Some(pixels) = decoded(data, (width, height)) else { return };
    let inside = |x: usize, y: usize| oval.out(x, y).powi(2) <= 0.8;
    let whites: Vec<Px> = (0..pixels.len()).filter(|&i| inside(i % width, i / width) && is_white(pixels[i])).map(|i| pixels[i]).collect();
    let white: [u8; 3] = std::array::from_fn(|i| (whites.iter().map(|px| usize::from(px[i])).sum::<usize>() / whites.len().max(1)) as u8);
    let (lines, pen) = glyph.map_or((&[][..], 0.0), |glyph| (glyph.lines, glyph.width));
    let points: Vec<[f32; 2]> = lines.iter().map(|&at| oval.point(at)).collect();
    let pen = pen * oval.half[1] / 2.0;
    let edge = pen + (oval.half[1] * 0.06).max(1.2);
    cmpr_repaint(data, width, height, |x, y, px| {
        if !inside(x as usize, y as usize) {
            return px;
        }
        let at = [x as f32 + 0.5, y as f32 + 0.5];
        let away = points.windows(2).map(|line| distance(at, line[0], line[1])).fold(f32::MAX, f32::min);
        let bare = if is_white(px) { px } else { [white[0], white[1], white[2], 255] };
        let lined = outline.map_or(bare, |outline| mix(bare, outline, (edge - away + 0.5).clamp(0.0, 1.0)));
        mix(lined, ink, (pen - away + 0.5).clamp(0.0, 1.0))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_letter_goes_on_the_white_patch() {
        let (size, red) = (64usize, [220, 20, 20, 255]);
        let mut data = vec![0u8; size * size / 2];
        cmpr_repaint(&mut data, size, size, |x, y, _| if (16..40).contains(&x) && (20..44).contains(&y) { [250, 250, 250, 255] } else { red });
        let oval = draw(&mut data, (size, size), &W, [0, 0, 255], None).unwrap();
        assert_eq!((oval.middle, oval.half), ([28.0, 32.0], [12.0, 12.0]));
        let rgba = gxtex::decode(gxtex::CMPR, 64, 64, &data, None).unwrap();
        let at = |x: usize, y: usize| <[u8; 3]>::try_from(&rgba[(y * size + x) * 4..][..3]).unwrap();
        assert!(at(28, 31)[2] > 200 && at(28, 31)[0] < 60, "{:?}", at(28, 31));
        assert!(at(4, 4)[0] > 200 && at(4, 4)[2] < 40);
    }

    #[test]
    fn a_picture_with_no_white_is_left_alone() {
        let mut data = vec![0u8; 32 * 32 / 2];
        assert!(draw(&mut data, (32, 32), &GAMMA, [0; 3], None).is_none());
        assert!(data.iter().all(|&b| b == 0));
    }
}
