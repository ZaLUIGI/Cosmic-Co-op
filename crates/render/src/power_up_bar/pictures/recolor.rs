//! Colour changes that make one item's picture into another's.

/// Hue in degrees, saturation and value of an RGB colour.
fn to_hsv(px: [u8; 4]) -> (f32, f32, f32) {
    let [r, g, b] = [0, 1, 2].map(|k| px[k] as f32 / 255.0);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let hue = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d + 6.0) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (hue, if max > 0.0 { d / max } else { 0.0 }, max)
}

pub fn from_hsv(h: f32, s: f32, v: f32, a: u8) -> [u8; 4] {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let [r, g, b] = [r, g, b].map(|c| ((c + m) * 255.0) as u8);
    [r, g, b, a]
}

/// The Fire Flower's reds and oranges turned icy blue.
pub fn icy(px: [u8; 4]) -> [u8; 4] {
    let (h, s, v) = to_hsv(px);
    if s < 0.3 || !(h < 70.0 || h > 320.0) {
        return px;
    }
    from_hsv(185.0 + (if h < 70.0 { h } else { 0.0 }).min(60.0) * 0.25, s * 0.75, (v * 1.05).min(1.0), px[3])
}
