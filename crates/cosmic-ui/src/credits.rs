//! The small lines on the title: who made this and which version it is at the foot, and for a while news at the top.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};

use crate::image::Plane;
use crate::layout::{Colour, HEIGHT, Painting};

const FONT: &[u8] = include_bytes!("../assets/ProggyClean.ttf");
/// The font's letters fill whole pixels at this height only.
const FONT_HEIGHT: f32 = 13.0;

const CREDIT: &str = "Developed by NG3A Team";
const CREDIT_HEIGHT: f32 = 13.0;
const CREDIT_COLOUR: Colour = [1.0, 240.0 / 255.0, 170.0 / 255.0, 1.0];
const CREDIT_SHADOW: Colour = [0.0, 10.0 / 255.0, 40.0 / 255.0, 190.0 / 255.0];
const VERSION_HEIGHT: f32 = 11.0;
const VERSION_COLOUR: Colour = [1.0, 1.0, 1.0, 210.0 / 255.0];
const VERSION_SHADOW: Colour = [0.0, 10.0 / 255.0, 40.0 / 255.0, 170.0 / 255.0];
const NEWS_COLOUR: Colour = [1.0, 205.0 / 255.0, 120.0 / 255.0, 1.0];
const NEWS_SECONDS: f32 = 6.0;
/// From the picture's top edge.
const NEWS_MARGIN: f32 = 12.0;
/// From the picture's edges.
const MARGIN: [f32; 2] = [8.0, 6.0];

pub struct Credits {
    credit: Plane,
    version: Plane,
    news: Option<News>,
}

struct News {
    text: String,
    picture: Plane,
    /// Seconds it is still shown.
    left: f32,
}

impl Credits {
    pub fn new(version: &str) -> Credits {
        Credits { credit: set(CREDIT), version: set(version), news: None }
    }

    pub fn tell(&mut self, text: &str) {
        self.news = Some(News { text: text.into(), picture: set(text), left: NEWS_SECONDS });
    }

    pub fn update(&mut self, seconds: f32) {
        if let Some(news) = &mut self.news {
            news.left -= seconds;
        }
        self.news.take_if(|news| news.left <= 0.0);
    }

    pub fn draw(&self, painting: &mut Painting, width: f32) {
        let mut line = |name, picture: &Plane, height: f32, left: f32, colour, shadow, drop: f32| {
            let at = [left, MARGIN[1] + height - HEIGHT / 2.0];
            painting.stamp(name, picture, [at[0] + drop, at[1] - drop], height / FONT_HEIGHT, shadow);
            painting.stamp(name, picture, at, height / FONT_HEIGHT, colour);
        };
        let wide = |picture: &Plane, height: f32| picture.w as f32 * height / FONT_HEIGHT;
        let right = width / 2.0 - MARGIN[0] - wide(&self.version, VERSION_HEIGHT);
        line("version", &self.version, VERSION_HEIGHT, right, VERSION_COLOUR, VERSION_SHADOW, 0.7);
        let middle = -wide(&self.credit, CREDIT_HEIGHT) / 2.0;
        line("credit", &self.credit, CREDIT_HEIGHT, middle, CREDIT_COLOUR, CREDIT_SHADOW, 1.5);
        if let Some(news) = &self.news {
            let at = [-(news.picture.w as f32) / 2.0, HEIGHT / 2.0 - NEWS_MARGIN];
            painting.stamp(&news.text, &news.picture, at, 1.0, NEWS_COLOUR);
        }
    }
}

/// A line of text as a picture, `FONT_HEIGHT` pixels high.
fn set(text: &str) -> Plane {
    let font = FontRef::try_from_slice(FONT).expect("the built-in font is whole");
    let font = font.as_scaled(PxScale::from(FONT_HEIGHT));
    let width: f32 = text.chars().map(|letter| font.h_advance(font.glyph_id(letter))).sum();
    let mut out = Plane::new((width.ceil() as usize).max(1), FONT_HEIGHT as usize);
    let mut pen = 0.0;
    for letter in text.chars() {
        let id = font.glyph_id(letter);
        let glyph = id.with_scale_and_position(FONT_HEIGHT, point(pen, font.ascent().round() + 1.0));
        if let Some(outline) = font.font.outline_glyph(glyph) {
            let corner = outline.px_bounds().min;
            outline.draw(|x, y, cover| {
                let (x, y) = (corner.x as i32 + x as i32, corner.y as i32 + y as i32);
                if (0..out.w as i32).contains(&x) && (0..out.h as i32).contains(&y) {
                    out.set(x as usize, y as usize, cover.min(1.0));
                }
            });
        }
        pen += font.h_advance(id);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_goes_after_a_while() {
        let mut credits = Credits::new("1");
        credits.tell("Left the session.");
        credits.update(NEWS_SECONDS - 1.0);
        assert!(credits.news.is_some());
        credits.update(1.5);
        assert!(credits.news.is_none());
    }

    #[test]
    fn letters_are_set_side_by_side() {
        assert_eq!((set("NG3A").w, set("NG3A").h), (28, 13));
        assert!(set("A").v.iter().any(|&cover| cover > 0.9));
    }
}
