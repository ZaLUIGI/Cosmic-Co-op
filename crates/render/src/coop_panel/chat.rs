//! The chat: the lines that were said, fading out, and the box the player types in.

use std::collections::VecDeque;
use std::time::Instant;

use egui::{Align2, Color32, Event, Key, Painter, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use sb4_look::ui::theme::Face;
use sb4_look::ui::widgets::faded;
use sb4_look::ui::{Cx, color, fade, mix};

use super::{CHAT_MAX, Ink, see_through};

/// Lines kept, and the most that stay on the picture while the box is shut.
const KEPT: usize = 12;
const SHOWN: usize = 6;
/// A line is shown whole this long, then fades, and is gone after `GONE`.
const WHOLE: f64 = 8.0;
const GONE: f64 = 10.0;
/// Sizes at scale 1.
const TEXT: f32 = 22.0;
const LINE: f32 = 28.0;
const PAD: f32 = 14.0;
const EDGE: f32 = 16.0;
const RING: f32 = 9.0;
const LINE_GAP: f32 = 5.0;
/// The band along the bottom of the open window, and the field in it.
const BAND: f32 = 56.0;
const FIELD: f32 = 38.0;
/// How much of the picture's width the chat takes.
const WIDTH: f32 = 0.42;
const BLINK_PERIOD: f64 = 1.2;
const BLINK_ON: f64 = 0.8;

pub(super) struct Line {
    pub name: String,
    pub colour: [u8; 3],
    pub text: String,
    pub at: Instant,
}

pub(super) struct Chat {
    pub open: bool,
    text: String,
    /// Where the next letter goes, in bytes.
    cursor: usize,
    /// How far the text is pushed left to keep the cursor in the box, in points.
    scroll: f32,
    edited: Option<Instant>,
    lines: VecDeque<Line>,
}

impl Chat {
    pub const fn new() -> Chat {
        Chat { open: false, text: String::new(), cursor: 0, scroll: 0.0, edited: None, lines: VecDeque::new() }
    }

    pub fn open(&mut self, now: Instant) {
        self.open = true;
        self.edited = Some(now);
    }

    pub fn close(&mut self) {
        self.open = false;
        self.text.clear();
        self.cursor = 0;
        self.scroll = 0.0;
    }

    pub fn say(&mut self, line: Line) {
        self.lines.push_back(line);
        while self.lines.len() > KEPT {
            self.lines.pop_front();
        }
    }

    /// The lines on the picture at `now`, the newest first, with how solid each is (0 to 1).
    pub fn visible(&self, now: Instant) -> Vec<(&Line, f32)> {
        let mut shown = Vec::new();
        for line in self.lines.iter().rev() {
            if !self.open && shown.len() >= SHOWN {
                break;
            }
            let age = now.saturating_duration_since(line.at).as_secs_f64();
            if !self.open && age > GONE {
                continue;
            }
            let alpha = if self.open || age < WHOLE { 1.0 } else { ((GONE - age) / (GONE - WHOLE)) as f32 };
            shown.push((line, alpha));
        }
        shown
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// One thing the player did with the keyboard while the box is open. Returns the line to send,
    /// when this was the press that sends it.
    pub fn event(&mut self, event: &Event, now: Instant) -> Option<String> {
        self.edited = Some(now);
        match event {
            Event::Text(text) | Event::Paste(text) => self.insert(text),
            Event::Key { key, pressed: true, modifiers, .. } if !modifiers.ctrl => return self.key(*key),
            _ => {}
        }
        None
    }

    fn key(&mut self, key: Key) -> Option<String> {
        match key {
            Key::Enter => {
                let text = std::mem::take(&mut self.text);
                self.close();
                return text.chars().any(|c| c != ' ').then_some(text);
            }
            Key::Escape => self.close(),
            Key::Backspace => self.remove(self.before()?..self.cursor),
            Key::Delete => self.remove(self.cursor..self.after()?),
            Key::ArrowLeft => self.cursor = self.before().unwrap_or(0),
            Key::ArrowRight => self.cursor = self.after().unwrap_or(self.cursor),
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.text.len(),
            _ => {}
        }
        None
    }

    fn before(&self) -> Option<usize> {
        self.text[..self.cursor].char_indices().next_back().map(|(i, _)| i)
    }

    fn after(&self) -> Option<usize> {
        self.text[self.cursor..].chars().next().map(|c| self.cursor + c.len_utf8())
    }

    fn remove(&mut self, range: std::ops::Range<usize>) {
        self.text.replace_range(range.clone(), "");
        self.cursor = range.start;
    }

    fn insert(&mut self, typed: &str) {
        for c in typed.chars().filter(|c| !c.is_control()) {
            if self.text.len() + c.len_utf8() > CHAT_MAX {
                break;
            }
            self.text.insert(self.cursor, c);
            self.cursor += c.len_utf8();
        }
    }

    fn cursor_shown(&self, now: Instant) -> bool {
        let since = self.edited.map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f64());
        since % BLINK_PERIOD <= BLINK_ON
    }
}

/// The scroll that keeps a cursor `at` points along the text inside a box `room` points wide.
fn keep_in_view(scroll: f32, at: f32, room: f32) -> f32 {
    if at < scroll {
        at
    } else if at > scroll + room - 1.0 {
        at - room + 1.0
    } else {
        scroll
    }
}

/// The menus' lettering, with the system's for what the game's font has no letters for.
struct Pen<'a> {
    cx: &'a Cx<'a>,
    ink: &'a Ink<'a>,
}

impl Pen<'_> {
    fn size(&self) -> f32 {
        TEXT * self.cx.s
    }

    fn width(&self, text: &str) -> f32 {
        if self.cx.theme.covers(text) { self.cx.theme.measure(Face::Body, text, self.size()) } else { self.ink.width(text, self.size()) }
    }

    fn wrap(&self, text: &str, width: f32) -> Vec<String> {
        if self.cx.theme.covers(text) {
            return self.cx.theme.wrap(Face::Body, text, self.size(), width);
        }
        let laid = self.ink.wrapped(text, self.size(), Color32::WHITE, width);
        laid.rows.iter().map(|row| row.text()).collect()
    }

    /// Writes `text` from `at`, the middle of its left side.
    fn write(&self, painter: &Painter, at: Pos2, text: &str, colour: Color32) {
        if self.cx.theme.covers(text) {
            self.cx.theme.text(painter, Face::Body, at, Align2::LEFT_CENTER, text, self.size(), colour);
        } else {
            painter.galley(at - vec2(0.0, self.size() / 2.0), self.ink.layout(text, self.size(), colour), colour);
        }
    }
}

/// A line laid out to be drawn: who said it, what in how many rows, and how solid it is.
struct Laid {
    name: String,
    name_width: f32,
    colour: Color32,
    rows: Vec<String>,
    width: f32,
    alpha: f32,
}

impl Laid {
    fn new(pen: &Pen, line: &Line, alpha: f32, room: f32) -> Laid {
        let name = format!("{}: ", line.name);
        let name_width = pen.width(&name);
        let rows = pen.wrap(&line.text, (room - name_width).max(room / 3.0));
        let widest = rows.iter().map(|row| pen.width(row)).fold(0.0, f32::max);
        let colour = mix(see_through(line.colour, 255), color::TEXT, 0.25);
        Laid { name, name_width, colour, rows, width: name_width + widest, alpha }
    }

    fn height(&self, s: f32) -> f32 {
        self.rows.len() as f32 * LINE * s
    }

    fn draw(&self, pen: &Pen, at: Pos2) {
        let line = LINE * pen.cx.s;
        pen.write(pen.ink.painter, at + vec2(0.0, line / 2.0), &self.name, fade(self.colour, self.alpha));
        for (i, row) in self.rows.iter().enumerate() {
            let at = at + vec2(self.name_width, (i as f32 + 0.5) * line);
            pen.write(pen.ink.painter, at, row, fade(color::TEXT, self.alpha));
        }
    }
}

/// Paints the lines, and the window they are in while the box is open, on a layout `layout` points big whose points are `pixel` of a
/// screen pixel.
pub(super) fn draw(ink: &Ink, cx: &Cx, chat: &mut Chat, now: Instant, layout: Vec2, pixel: f32) {
    let s = cx.s;
    let pen = Pen { cx, ink };
    let room = layout.x * WIDTH - 2.0 * PAD * s;
    let lines: Vec<Laid> = chat.visible(now).into_iter().map(|(line, alpha)| Laid::new(&pen, line, alpha, room)).collect();
    if chat.open {
        draw_window(&pen, chat, &lines, now, layout, pixel);
        return;
    }
    let mut bottom = lowest(layout, s);
    for line in &lines {
        let plate = Rect::from_min_max(pos2(EDGE * s, bottom - line.height(s) - 6.0 * s), pos2((EDGE + 2.0 * PAD) * s + line.width, bottom));
        cx.theme.game_box(ink.painter, plate, faded(cx.plate_style(fade(color::PANEL_TOP, 0.92), 12.0 * s), line.alpha));
        line.draw(&pen, plate.min + vec2(PAD, 3.0) * s);
        bottom = plate.top() - LINE_GAP * s;
    }
}

/// How far down the layout the chat reaches. On a phone it stays above the keyboard and the stick,
/// which take the screen's lower half.
fn lowest(layout: Vec2, s: f32) -> f32 {
    if sb4_look::ui::phone() { layout.y * 0.43 } else { layout.y - EDGE * s }
}

/// The game's window with the lines on its sheet, as many as fit, and the field in the band under it.
fn draw_window(pen: &Pen, chat: &mut Chat, lines: &[Laid], now: Instant, layout: Vec2, pixel: f32) {
    let (cx, s) = (pen.cx, pen.cx.s);
    let most = if sb4_look::ui::phone() { layout.y * 0.12 } else { layout.y * 0.6 };
    let mut height = 0.0;
    let shown = lines.iter().take_while(|line| {
        height += line.height(s) + LINE_GAP * s;
        height <= most
    });
    let shown: Vec<&Laid> = shown.collect();
    let text: f32 = shown.iter().map(|line| line.height(s) + LINE_GAP * s).sum();
    let sheet_height = if shown.is_empty() { 0.0 } else { text + PAD * s };
    let bottom = lowest(layout, s);
    let window = Rect::from_min_max(pos2(EDGE * s, bottom - BAND * s - sheet_height - 2.0 * RING * s), pos2(EDGE * s + layout.x * WIDTH, bottom));
    cx.theme.game_box(pen.ink.painter, window, cx.panel_style());
    let sheet = Rect::from_min_size(window.min + vec2(RING, 2.0 * RING) * s, vec2(window.width() - 2.0 * RING * s, sheet_height));
    cx.theme.fill_v(pen.ink.painter, sheet, color::PANEL_TOP, color::PANEL);
    let mut y = sheet.bottom() - (PAD / 2.0) * s;
    for line in shown {
        y -= line.height(s) + LINE_GAP * s;
        line.draw(pen, pos2(window.left() + PAD * s, y + LINE_GAP * s / 2.0));
    }
    let middle = (sheet.bottom() + window.bottom()) / 2.0;
    let field = Rect::from_center_size(pos2(window.center().x, middle), vec2(window.width() - 2.0 * PAD * s, FIELD * s));
    draw_field(pen, chat, now, field, pixel);
}

fn draw_field(pen: &Pen, chat: &mut Chat, now: Instant, field: Rect, pixel: f32) {
    let (cx, s) = (pen.cx, pen.cx.s);
    cx.theme.game_box(pen.ink.painter, field, cx.field_style(true));
    let inside = field.shrink2(vec2(12.0 * s, 0.0));
    let painter = pen.ink.painter.with_clip_rect(inside.expand(pixel));
    let before = pen.width(&chat.text[..chat.cursor]);
    chat.scroll = keep_in_view(chat.scroll, before, inside.width());
    let start = pos2(inside.left() - chat.scroll, inside.center().y);
    pen.write(&painter, start, &chat.text, color::TEXT);
    if chat.cursor_shown(now) {
        let x = start.x + before;
        let half = pen.size() / 2.0;
        painter.line_segment([pos2(x, start.y - half), pos2(x, start.y + half)], Stroke::new(1.5 * pixel, color::TEXT));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn line(text: &str, at: Instant) -> Line {
        Line { name: "Bob".into(), colour: [230, 50, 45], text: text.into(), at }
    }

    fn typed(chat: &mut Chat, text: &str) {
        chat.event(&Event::Text(text.into()), Instant::now());
    }

    fn press(chat: &mut Chat, key: Key) -> Option<String> {
        chat.event(&Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }, Instant::now())
    }

    #[test]
    fn lines_are_whole_then_fade_then_go_unless_the_box_is_open() {
        let start = Instant::now();
        let mut chat = Chat::new();
        chat.say(line("hi", start));
        let at = |s: f64| start + Duration::from_secs_f64(s);
        assert_eq!(chat.visible(at(7.9))[0].1, 1.0);
        assert!((chat.visible(at(9.0))[0].1 - 0.5).abs() < 1e-3);
        assert!(chat.visible(at(10.5)).is_empty());
        chat.open(at(10.5));
        assert_eq!(chat.visible(at(60.0))[0].1, 1.0);
    }

    #[test]
    fn a_shut_box_shows_six_lines_and_an_open_one_all_twelve() {
        let now = Instant::now();
        let mut chat = Chat::new();
        for i in 0..14 {
            chat.say(line(&i.to_string(), now));
        }
        assert_eq!(chat.lines.len(), 12);
        let shut: Vec<_> = chat.visible(now).iter().map(|(l, _)| l.text.clone()).collect();
        assert_eq!(shut, ["13", "12", "11", "10", "9", "8"]);
        chat.open(now);
        assert_eq!(chat.visible(now).len(), 12);
    }

    #[test]
    fn typing_edits_and_enter_sends_what_is_not_blank() {
        let mut chat = Chat::new();
        chat.open(Instant::now());
        typed(&mut chat, "helo");
        press(&mut chat, Key::ArrowLeft);
        typed(&mut chat, "l");
        assert_eq!(chat.text, "hello");
        press(&mut chat, Key::Home);
        press(&mut chat, Key::Delete);
        press(&mut chat, Key::End);
        press(&mut chat, Key::Backspace);
        assert_eq!(chat.text, "ell");
        assert_eq!(press(&mut chat, Key::Enter), Some("ell".into()));
        assert!(!chat.open && chat.text.is_empty());
        chat.open(Instant::now());
        typed(&mut chat, "   ");
        assert_eq!(press(&mut chat, Key::Enter), None);
        assert!(!chat.open);
    }

    #[test]
    fn escape_throws_the_text_away_and_the_box_holds_a_limited_number_of_bytes() {
        let mut chat = Chat::new();
        chat.open(Instant::now());
        typed(&mut chat, "gone");
        assert_eq!(press(&mut chat, Key::Escape), None);
        assert!(!chat.open && chat.text.is_empty());
        chat.open(Instant::now());
        typed(&mut chat, &"é".repeat(CHAT_MAX));
        assert_eq!(chat.text.len(), CHAT_MAX);
        chat.event(&Event::Paste("a\nb".into()), Instant::now());
        assert_eq!(chat.text.len(), CHAT_MAX);
    }

    #[test]
    fn the_text_scrolls_to_keep_the_cursor_in_the_box() {
        assert_eq!(keep_in_view(0.0, 50.0, 100.0), 0.0);
        assert_eq!(keep_in_view(0.0, 150.0, 100.0), 51.0);
        assert_eq!(keep_in_view(80.0, 30.0, 100.0), 30.0);
    }
}
