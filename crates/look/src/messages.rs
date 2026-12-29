//! The game's message text for the controller in use.
//!
//! The button prompts paint the controller in use over the game's pictures of the Wii Remote's
//! buttons, and the Wii Remote's own picture stands for the spin: "shake [it]" shows the button
//! that spins. A few messages use that picture, or the remote's name, for something else: point
//! it at the screen, tilt it to steer Fluzzard or the Star Ball, another one for a friend, its
//! batteries. Here those messages are given what they should say for a gamepad, the keyboard
//! and mouse, or a headset's controllers: the stick's picture where the stick steers, words for
//! what moves the pointer, a word for the controller where the remote itself was meant.
//!
//! The messages that speak to the second player (the Co-Star Luma's: the pause menu's pages on
//! it, the guide shown as that player joins, a Luma on Starship Mario) show that player's buttons
//! with the first player's pictures. While there is a second player, they are handed to the game
//! with three other pictures in place of A, B and the remote's own (the shake), which the button
//! prompts paint with what that player plays on (`prompts::Wii::SECOND`), and in the words for
//! that player's kind of controller.
//!
//! Nothing of the game's text is in the program. The messages are found by their files and
//! labels, each checked for the number of remote pictures it should have; what changes in one
//! is given by where it is in the message (the n-th picture, the clause around it, the
//! remote's name, a few words) and written in our own words, in each of the languages the game
//! has: English, French, Spanish, German, Italian, Japanese and traditional Chinese, for each
//! of its four versions (America's, Europe's, Japan's and Asia's; Europe's English, French and
//! Spanish are not America's word for word). The game's text is read from the player's files at
//! start, and the changed messages are only ever held in memory ([`Rewrites`]); the game is
//! handed them as it takes its text (`game/app/src/messages.rs`).
//!
//! What a message says is in `messages/table.rs`. The cutting into words, names and clauses
//! here knows spaces, the punctuation of the Latin languages, and that of Japanese and Chinese
//! (which have no spaces, full-width marks, and in Japanese the furigana codes above the
//! kanji).

use crate::assets::open_archive;
use crate::gamefiles::GameDir;
use sb4_settings::Prompts;
use std::collections::HashMap;

// ---------------------------------------------------------------------------------------------
// Who the text is for
// ---------------------------------------------------------------------------------------------

/// The kinds of controller other than the Wii's own that the text can differ for. Which pad, and
/// the player's bindings, are left to the pictures, which are painted for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    Pad,
    Keys,
    Vr,
}

impl Class {
    pub const ALL: [Class; 3] = [Class::Pad, Class::Keys, Class::Vr];

    /// The text for these prompts: None for the game's own.
    pub fn of(prompts: Prompts) -> Option<Class> {
        match prompts {
            Prompts::Wii => None,
            Prompts::KeyboardMouse => Some(Class::Keys),
            Prompts::Gamepad(_) => Some(Class::Pad),
            Prompts::Vr(_) => Some(Class::Vr),
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    fn name(self) -> &'static str {
        match self {
            Class::Pad => "gamepad",
            Class::Keys => "keyboard",
            Class::Vr => "VR",
        }
    }
}

mod table;
use table::{Change, Dialect, Edit, Says, NUNCHUK, STICK_WORDS_BEFORE, TARGETS};

// ---------------------------------------------------------------------------------------------
// Text as the game has it
// ---------------------------------------------------------------------------------------------

/// A control code's first unit, and that of the end of a region (two units follow it).
const CODE: u16 = 0x0E;
const REGION_END: u16 = 0x0F;
const NEWLINE: u16 = 0x0A;
const SPACE: u16 = 0x20;
/// The picture font's code group, and the pictures used here: the Wii Remote, the Nunchuk
/// (painted as the controller itself), the pointer and the Nunchuk's stick (painted as the stick
/// that moves Mario).
const PICTURES: u16 = 3;
const REMOTE_PICTURE: u16 = 3;
const PAD_PICTURE: u16 = 4;
const CURSOR_PICTURE: u16 = 10;
const STICK_PICTURE: u16 = 15;
/// The colour code (group 0, type 3), the colour the game picks out directions with in its
/// lessons, and the code's "back to the text's own colour".
const COLOUR: (u16, u16) = (0, 3);
const EMPHASIS: u16 = 0x0003;
const OWN_COLOUR: u16 = 0xFFFF;
/// The furigana code (group 0, type 0): the number of bytes of the kanji it goes over, of the
/// reading, and the reading's letters. The kanji follow it as ordinary letters.
const RUBY: (u16, u16) = (0, 0);
/// The page break (group 1, type 1): the next box of text.
const PAGE: (u16, u16) = (1, 1);
/// The player's name (group 5), about as wide as five letters.
const NAME_GROUP: u16 = 5;

/// A letter or a whole control code.
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Char(u16),
    Code(Vec<u16>),
}

impl Piece {
    fn picture(number: u16) -> Piece {
        Piece::Code(vec![CODE, PICTURES, number, 2, number])
    }

    fn colour(colour: u16) -> Piece {
        Piece::Code(vec![CODE, COLOUR.0, COLOUR.1, 2, colour])
    }

    /// Group and type of a control code.
    fn code(&self) -> Option<(u16, u16)> {
        match self {
            Piece::Code(units) if units.first() == Some(&CODE) => Some((*units.get(1)?, *units.get(2)?)),
            _ => None,
        }
    }

    /// A code that only sets the colour of the text after it.
    fn is_colour(&self) -> bool {
        self.code() == Some(COLOUR)
    }

    /// The furigana code, which puts the reading above the kanji that follow it.
    fn ruby(base: &str, reading: &str) -> Vec<Piece> {
        let (base, reading): (Vec<u16>, Vec<u16>) = (base.encode_utf16().collect(), reading.encode_utf16().collect());
        let mut code = vec![CODE, RUBY.0, RUBY.1, (2 * (2 + reading.len())) as u16, (2 * base.len()) as u16, (2 * reading.len()) as u16];
        code.extend(&reading);
        std::iter::once(Piece::Code(code)).chain(base.into_iter().map(Piece::Char)).collect()
    }

    /// How many letters a furigana code puts its reading over (the kanji that follow it).
    fn ruby_base(&self) -> Option<usize> {
        match self {
            Piece::Code(units) if self.code() == Some(RUBY) => Some(*units.get(4)? as usize / 2),
            _ => None,
        }
    }

    fn is_remote(&self) -> bool {
        matches!(self, Piece::Code(units) if units[..] == [CODE, PICTURES, REMOTE_PICTURE, 2, REMOTE_PICTURE])
    }

    fn colour_of(&self) -> Option<u16> {
        match self {
            Piece::Code(units) if self.code() == Some(COLOUR) => units.get(4).copied(),
            _ => None,
        }
    }

    fn is_page(&self) -> bool {
        self.code() == Some(PAGE)
    }

    fn is(&self, c: char) -> bool {
        *self == Piece::Char(c as u16)
    }

    fn is_space(&self) -> bool {
        matches!(self, Piece::Char(SPACE | NEWLINE))
    }

    /// How wide it is drawn, in letters: a picture is about two, the player's name five, a
    /// full-width character (kanji, kana and the marks of Japanese and Chinese) two.
    fn width(&self) -> usize {
        match self {
            Piece::Char(c) if is_full_width(*c) => 2,
            Piece::Char(_) => 1,
            Piece::Code(_) => match self.code() {
                Some((PICTURES, _)) => 2,
                Some((NAME_GROUP, _)) => 5,
                _ => 0,
            },
        }
    }
}

fn pieces(units: &[u16]) -> Option<Vec<Piece>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < units.len() {
        let count = match units[i] {
            CODE => 4 + (*units.get(i + 3)? as usize).div_ceil(2),
            REGION_END => 3,
            _ => 1,
        };
        let piece = units.get(i..i + count)?;
        out.push(if count == 1 { Piece::Char(piece[0]) } else { Piece::Code(piece.to_vec()) });
        i += count;
    }
    Some(out)
}

fn units(pieces: &[Piece]) -> Vec<u16> {
    let mut out = Vec::new();
    for piece in pieces {
        match piece {
            Piece::Char(c) => out.push(*c),
            Piece::Code(units) => out.extend_from_slice(units),
        }
    }
    out
}

/// Whether a character is drawn a full width: the kana, the kanji and the full-width marks (the
/// half-width katakana, which are one, are not).
fn is_full_width(c: u16) -> bool {
    matches!(c, 0x1100..=0x11FF | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF01..=0xFF60 | 0xFFE0..=0xFFE6)
}

/// Whether the text at `i` ends a clause (and a sentence): the Latin marks and the full-width
/// ones of Japanese and Chinese; a row of middle dots is Japanese's ellipsis.
fn ends_clause(text: &[Piece], i: usize) -> bool {
    const MARKS: &str = ".!?,;:…。！？，、；：";
    const DOTS: [char; 2] = ['・', '･'];
    let Piece::Char(c) = text[i] else { return false };
    let Some(c) = char::from_u32(c as u32) else { return false };
    let dot_at = |j: usize| matches!(text.get(j), Some(Piece::Char(d)) if char::from_u32(*d as u32).is_some_and(|d| DOTS.contains(&d)));
    MARKS.contains(c) || (DOTS.contains(&c) && (dot_at(i + 1) || (i > 0 && dot_at(i - 1))))
}

/// A search text as pieces; `{stick}` and `{pad}` in it are those pictures.
fn pattern(find: &str) -> Vec<Piece> {
    template(find, Dialect::ENGLISH, Class::Pad, None)
}

/// Where `pattern` ends if the text has it at `at`. A space in it is any space or line break;
/// colour codes and furigana between its pieces are looked past (a name is often coloured in
/// two parts).
fn match_at(text: &[Piece], at: usize, pattern: &[Piece]) -> Option<usize> {
    let mut i = at;
    for (k, want) in pattern.iter().enumerate() {
        if k > 0 {
            while text.get(i).is_some_and(|p| p.is_colour() || p.ruby_base().is_some()) {
                i += 1;
            }
        }
        let have = text.get(i)?;
        if have != want && !(want.is(' ') && have.is_space()) {
            return None;
        }
        i += 1;
    }
    (!pattern.is_empty()).then_some(i)
}

// ---------------------------------------------------------------------------------------------
// Making the changes
// ---------------------------------------------------------------------------------------------

/// The n-th remote picture's place.
fn nth_picture(text: &[Piece], n: usize) -> Option<usize> {
    text.iter().enumerate().filter(|(_, p)| p.is_remote()).map(|(i, _)| i).nth(n.checked_sub(1)?)
}

/// The n-th place one of `finds` is (the first of them that fits where, so the longest first),
/// as where it starts and ends. The furigana over kanji it begins with go with it, and a place
/// that cuts the kanji a furigana is over in two is none.
fn nth_match(text: &[Piece], finds: &[&str], n: usize) -> Option<(usize, usize)> {
    let patterns: Vec<Vec<Piece>> = finds.iter().map(|f| pattern(f)).collect();
    let (mut found, mut i) = (0, 0);
    while i < text.len() {
        match patterns.iter().find_map(|p| match_at(text, i, p)) {
            Some(end) => {
                let start = if i > 0 && text[i - 1].ruby_base().is_some() { i - 1 } else { i };
                let cut = (start..end).any(|j| text[j].ruby_base().is_some_and(|base| j + 1 + base > end));
                if cut {
                    i += 1;
                    continue;
                }
                found += 1;
                if found == n {
                    return Some((start, end));
                }
                i = end;
            }
            None => i += 1,
        }
    }
    None
}

/// Where the word before `at` starts, past the spaces and codes between; none across a page
/// break.
fn word_before(text: &[Piece], at: usize) -> Option<usize> {
    let mut i = at;
    while i > 0 && (text[i - 1].is_space() || matches!(text[i - 1], Piece::Code(_))) && !text[i - 1].is_page() {
        i -= 1;
    }
    let end = i;
    while i > 0 && matches!(text[i - 1], Piece::Char(_)) && !text[i - 1].is_space() {
        i -= 1;
    }
    (i < end).then_some(i)
}

/// Where the clause around `at` starts: after the punctuation (or page break) before it and the
/// spaces after that.
fn clause_start(text: &[Piece], at: usize) -> usize {
    let mut start = at;
    while start > 0 && !ends_clause(text, start - 1) && !text[start - 1].is_page() {
        start -= 1;
    }
    while start < at && text[start].is_space() {
        start += 1;
    }
    start
}

/// The clause around `at`: from after the punctuation (or page break) before it and the spaces
/// after that, to the end of the punctuation after it; with `more`, that many clauses further.
fn clause(text: &[Piece], at: usize, more: usize) -> Option<(usize, usize)> {
    let start = clause_start(text, at);
    let mut end = at;
    for _ in 0..=more {
        while end < text.len() && text[end].is_space() {
            end += 1;
        }
        while end < text.len() && !ends_clause(text, end) {
            if text[end].is_page() {
                return None;
            }
            end += 1;
        }
        if end == text.len() {
            return None;
        }
        while end < text.len() && ends_clause(text, end) {
            end += 1;
        }
    }
    Some((start, end))
}

/// The colour in effect after `pieces`: the last colour code's, None if there is none.
fn colour_after(pieces: &[Piece]) -> Option<u16> {
    pieces.iter().rev().find_map(Piece::colour_of)
}

/// A template's pieces, in the words of `dialect`. `before` is the colour in effect where it
/// goes, which a `]` goes back to.
fn template(put: &str, dialect: Dialect, class: Class, before: Option<u16>) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut rest = put;
    while let Some(c) = rest.chars().next() {
        // A marker: `{remote}`, `{stick}`, `{cursor}`, `{pad}`, `{pointer}`, `{pic:N}` for another
        // of the game's pictures, `{ruby:kanji:reading}`.
        let marker = rest.strip_prefix('{').and_then(|r| r.split_once('}')).map(|(m, _)| m);
        let made = marker.and_then(|m| match m.split(':').collect::<Vec<_>>()[..] {
            ["remote"] => Some(vec![Piece::picture(REMOTE_PICTURE)]),
            ["stick"] => Some(vec![Piece::picture(STICK_PICTURE)]),
            ["cursor"] => Some(vec![Piece::picture(CURSOR_PICTURE)]),
            ["pad"] => Some(vec![Piece::picture(PAD_PICTURE)]),
            ["pointer"] => Some(dialect.pointer(class).encode_utf16().map(Piece::Char).collect()),
            ["pic", number] => Some(vec![Piece::picture(number.parse().ok()?)]),
            ["ruby", base, reading] => Some(Piece::ruby(base, reading)),
            _ => None,
        });
        if let (Some(made), Some(m)) = (made, marker) {
            out.extend(made);
            rest = &rest[m.len() + 2..];
            continue;
        }
        match c {
            '[' => out.push(Piece::colour(EMPHASIS)),
            ']' => out.push(Piece::colour(before.unwrap_or(OWN_COLOUR))),
            c => {
                let mut buf = [0u16; 2];
                out.extend(c.encode_utf16(&mut buf).iter().map(|&u| Piece::Char(u)));
            }
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The game's pictures of the first player's A and B, which the second player's messages use
/// too.
const A_PICTURE: u16 = 0;
const B_PICTURE: u16 = 1;

/// A text for the second player: its A, B and the remote's own picture (the shake) in the
/// pictures the prompts paint with that player's buttons.
fn for_second(text: Vec<Piece>) -> Vec<Piece> {
    use crate::prompts::Wii;
    text.into_iter()
        .map(|piece| match piece.code() {
            Some((PICTURES, A_PICTURE)) => Piece::picture(Wii::SecondA.number()),
            Some((PICTURES, B_PICTURE)) => Piece::picture(Wii::SecondB.number()),
            _ if piece.is_remote() => Piece::picture(Wii::SecondShake.number()),
            _ => piece,
        })
        .collect()
}

/// The text `original` says for `class` in `dialect` after `change`; None if the message is
/// not as the change expects.
fn rewrite(original: &[Piece], change: Change, dialect: Dialect, class: Class) -> Result<Vec<Piece>, &'static str> {
    let pictures = original.iter().filter(|p| p.is_remote()).count();
    if pictures != change.pictures {
        return Err("not the number of remote pictures expected");
    }
    // Every edit's span in the message as the game has it, then all made from the last back.
    let mut spans: Vec<(usize, usize, Vec<Piece>)> = Vec::new();
    for &edit in change.edits {
        let (start, end, put) = match edit {
            Edit::Picture(n, put) => {
                let at = nth_picture(original, n).ok_or("a picture is missing")?;
                (at, at + 1, put)
            }
            Edit::PictureAndWordBefore(n, put) => {
                let at = nth_picture(original, n).ok_or("a picture is missing")?;
                (word_before(original, at).ok_or("no word before a picture")?, at + 1, put)
            }
            Edit::WordBeforePicture(n, put) => {
                let at = nth_picture(original, n).ok_or("a picture is missing")?;
                let start = word_before(original, at).ok_or("no word before a picture")?;
                let mut end = start;
                while matches!(original[end], Piece::Char(_)) && !original[end].is_space() {
                    end += 1;
                }
                if put.is_empty() && start > 0 && original[start - 1].is(' ') {
                    (start - 1, end, put)
                } else {
                    (start, end, put)
                }
            }
            Edit::Clause { picture, more, put } => {
                let at = nth_picture(original, picture).ok_or("a picture is missing")?;
                let (start, end) = clause(original, at, more).ok_or("a clause does not end")?;
                (start, end, put)
            }
            Edit::Tail { picture, put } => {
                let at = nth_picture(original, picture).ok_or("a picture is missing")?;
                let start = clause_start(original, at);
                let end = original[at..].iter().position(Piece::is_page).map_or(original.len(), |p| at + p);
                (start, end, put)
            }
            Edit::Whole(put) => (0, original.len(), put),
            Edit::Name(n, put) | Edit::NameAndWordBefore(n, put) => {
                let (mut start, end) = nth_match(original, dialect.remote_names(), n).ok_or("the remote's name is missing")?;
                if matches!(edit, Edit::NameAndWordBefore(..)) {
                    start = word_before(original, start).ok_or("no word before the remote's name")?;
                }
                taken_out(original, start, end, put)
            }
            Edit::Text(n, find, put) => {
                let (start, end) = nth_match(original, &[find], n).ok_or("the words to change are missing")?;
                taken_out(original, start, end, put)
            }
            Edit::NunchukStick(n, put) => {
                let (at, end) = nth_match(original, &[NUNCHUK], n).ok_or("the Nunchuk's name is missing")?;
                let mut start = at;
                for _ in 0..STICK_WORDS_BEFORE {
                    start = word_before(original, start).ok_or("too few words before the Nunchuk's name")?;
                }
                (start, end, put)
            }
        };
        let before = colour_after(&original[..start]);
        let mut pieces = template(put, dialect, class, before);
        // What follows keeps the colour it had.
        if let Some(colour) = colour_after(&original[start..end]) {
            pieces.push(Piece::colour(colour));
        }
        spans.push((start, end, pieces));
    }
    spans.sort_by_key(|s| s.0);
    if spans.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err("two changes overlap");
    }
    let mut out = original.to_vec();
    for (start, end, pieces) in spans.into_iter().rev() {
        out.splice(start..end, pieces);
    }
    Ok(wrap(original, out, dialect))
}

/// The span `start..end` to put `put` in place of; with nothing to put, with a space beside it
/// as well: the one after, or else the one before (past the colours between).
fn taken_out(text: &[Piece], start: usize, end: usize, put: &'static str) -> (usize, usize, &'static str) {
    if !put.is_empty() {
        return (start, end, put);
    }
    let mut after = end;
    while text.get(after).is_some_and(Piece::is_colour) {
        after += 1;
    }
    let mut before = start;
    while before > 0 && text[before - 1].is_colour() {
        before -= 1;
    }
    if text.get(after).is_some_and(|p| p.is(' ')) {
        (start, after + 1, put)
    } else if before > 0 && text[before - 1].is(' ') {
        (before - 1, end, put)
    } else {
        (start, end, put)
    }
}

/// The lines of a text, as ranges of pieces between line breaks and page breaks.
fn lines(text: &[Piece]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, p) in text.iter().enumerate() {
        if p.is(char::from(NEWLINE as u8)) || p.is_page() {
            out.push((start, i));
            start = i + 1;
        }
    }
    out.push((start, text.len()));
    out
}

fn width(pieces: &[Piece]) -> usize {
    pieces.iter().map(Piece::width).sum()
}

/// The most lines a page may be given: the game's talk balloons take four, and French has many
/// pages of four.
const MOST_LINES: usize = 4;

/// How many lines each page of a text has.
fn page_lines(text: &[Piece]) -> Vec<usize> {
    text.split(Piece::is_page).map(|page| lines(page).len()).collect()
}

/// `changed` with its lines kept as wide as the widest of `original`'s at most: a line that is
/// wider has its last words moved to the start of the next line of its page, or to a new line.
/// A message of one line is left as it is (the game's own boxes of one line are sized to fit),
/// and so is one where a page would get more than [`MOST_LINES`] lines (and more than it had):
/// wider lines are better than a box that runs over.
fn wrap(original: &[Piece], changed: Vec<Piece>, dialect: Dialect) -> Vec<Piece> {
    let wrapped = wrap_lines(original, changed.clone(), dialect);
    let (before, after) = (page_lines(original), page_lines(&wrapped));
    let too_many = before.len() != after.len() || after.iter().zip(&before).any(|(&a, &b)| a > b.max(MOST_LINES));
    if too_many { changed } else { wrapped }
}

/// How good a place to end a line is before the piece at `i`, none where it may not be. With
/// spaces in the language (`spaced`) it is only at a space, which then goes. Without (Japanese
/// and Chinese) it is better at a space (Japanese has them between phrases) and after a mark
/// that ends a clause than between any two letters, and never inside a furigana's kanji, before
/// a mark that closes or ends, or after one that opens.
fn break_before(text: &[Piece], i: usize, spaced: bool, ruby: &[(usize, usize)]) -> Option<u8> {
    if text[i].is(' ') {
        return Some(if spaced { 1 } else { 3 });
    }
    const NOT_BEFORE: &str = "、。，．！？：；…・･ー～」』）〕】!?,.)";
    const NOT_AFTER: &str = "「『（〔【(";
    const AFTER: &str = "、。，！？…!?,";
    let char_of = |p: &Piece| match p {
        Piece::Char(c) => char::from_u32(*c as u32),
        _ => None,
    };
    // The letters either side, past the colours and furigana that take no room.
    let next = text[i..].iter().find(|p| !p.is_colour() && p.ruby_base().is_none());
    let before = text[..i].iter().rev().find(|p| !p.is_colour() && p.ruby_base().is_none());
    let previous = before.and_then(char_of);
    (!spaced
        && i > 0
        && !text[i].is_space()
        && !ruby.iter().any(|&(s, e)| s < i && i < e)
        && !next.and_then(char_of).is_some_and(|c| NOT_BEFORE.contains(c))
        && !previous.is_some_and(|c| NOT_AFTER.contains(c)))
    .then(|| if previous.is_some_and(|c| AFTER.contains(c)) { 3 } else { 1 })
}

/// Where each furigana code and the kanji it goes over are, as the code's place and the end of them.
fn ruby_spans(text: &[Piece]) -> Vec<(usize, usize)> {
    text.iter().enumerate().filter_map(|(i, p)| p.ruby_base().map(|n| (i, i + 1 + n))).collect()
}

fn wrap_lines(original: &[Piece], mut changed: Vec<Piece>, dialect: Dialect) -> Vec<Piece> {
    let original_lines = lines(original);
    if original_lines.len() < 2 {
        return changed;
    }
    let spaced = dialect.language.spaced();
    let most = original_lines.iter().map(|&(s, e)| width(&original[s..e])).max().unwrap_or(0);
    // A letter of Japanese or Chinese is a width of two: one more is not worth a line.
    let slack = if spaced { 0 } else { 2 };
    let mut line = 0;
    loop {
        let all = lines(&changed);
        let Some(&(start, end)) = all.get(line) else { break };
        if width(&changed[start..end]) <= most + slack {
            line += 1;
            continue;
        }
        // The best place before which the line fits: the last of the best.
        let ruby = ruby_spans(&changed);
        let mut fits: Option<(usize, u8)> = None;
        let mut w = 0;
        for i in start..end {
            let quality = break_before(&changed, i, spaced, &ruby);
            if let Some(quality) = quality.filter(|&q| w <= most && fits.is_none_or(|(_, best)| q >= best)) {
                fits = Some((i, quality));
            }
            w += changed[i].width();
        }
        let Some((at, _)) = fits.filter(|&(s, _)| s > start) else {
            line += 1;
            continue;
        };
        // Onto the next line of the page if there is one, else a line of their own.
        let next = changed.get(end).is_some_and(|p| p.is(char::from(NEWLINE as u8)));
        if changed[at].is(' ') {
            if next {
                changed[end] = Piece::Char(SPACE);
            }
            changed[at] = Piece::Char(NEWLINE);
        } else {
            if next {
                changed.remove(end);
            }
            changed.insert(at, Piece::Char(NEWLINE));
        }
        line += 1;
    }
    changed
}

// ---------------------------------------------------------------------------------------------
// The player's messages
// ---------------------------------------------------------------------------------------------

/// One message that changes: what the game has, and what it says for each kind of controller
/// (None where that is the same); for one that speaks to the second player, also what it says
/// to that player on each kind.
struct Rewritten {
    language: String,
    place: String,
    original: Vec<u16>,
    variants: [Option<Vec<u16>>; 3],
    second: Option<[Option<Vec<u16>>; 3]>,
}

/// The messages that change, read from the player's files: what the game has, to know them by
/// when it takes them, and what they say for each kind of controller.
#[derive(Default)]
pub struct Rewrites {
    texts: Vec<Rewritten>,
    by_hash: HashMap<u64, Vec<usize>>,
    longest: usize,
    skipped: Vec<String>,
    /// The messages the table says are fine as the game has them.
    fine: Vec<String>,
}

/// A hash of a text's units (FNV-1a), to know it by quickly.
fn hash(units: &[u16]) -> u64 {
    units.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &u| (h ^ u as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

impl Rewrites {
    /// Reads the messages from each language's message files in the game folder.
    pub fn read(game: &GameDir) -> Rewrites {
        let mut out = Rewrites::default();
        for folder in game.folders_in("LocalizeData") {
            let Some(dialect) = Dialect::of_folder(&folder) else { continue };
            let mut archives: HashMap<&str, Option<crate::formats::archive::Archive>> = HashMap::new();
            for target in TARGETS {
                let place = format!("{folder}/{}/{} {}", target.archive, target.file, target.label);
                let archive = archives
                    .entry(target.archive)
                    .or_insert_with(|| open_archive(game, &format!("LocalizeData/{folder}/MessageData/{}", target.archive)));
                let found = archive.as_ref().and_then(|a| {
                    let file = a.find_suffix(&format!("/{}", target.file)).or_else(|| a.find_suffix(target.file))?;
                    let messages = crate::formats::msbt::decode_units(a.bytes(file))?;
                    messages.into_iter().find(|(label, _)| label == target.label).map(|(_, units)| units)
                });
                match found {
                    None => out.skipped.push(format!("{place}: not found")),
                    Some(original) => out.add(&folder, place, original, target.says(dialect), dialect, target.for_second()),
                }
            }
        }
        out
    }

    fn add(&mut self, language_folder: &str, place: String, original: Vec<u16>, says: Says, dialect: Dialect, second: bool) {
        let change = match says {
            Says::Edits(change) => change,
            Says::Same(pictures) => Change { pictures, edits: &[] },
        };
        let Some(pieces) = pieces(&original) else {
            self.skipped.push(format!("{place}: its codes are cut short"));
            return;
        };
        let mut variants: [Option<Vec<u16>>; 3] = [None, None, None];
        let mut seconds: [Option<Vec<u16>>; 3] = [None, None, None];
        for class in Class::ALL {
            match rewrite(&pieces, change, dialect, class) {
                Ok(changed) => {
                    if second {
                        let theirs = units(&for_second(changed.clone()));
                        if theirs != original {
                            seconds[class.index()] = Some(theirs);
                        }
                    }
                    let changed = units(&changed);
                    if changed != original {
                        variants[class.index()] = Some(changed);
                    }
                }
                Err(why) => {
                    self.skipped.push(format!("{place}: {why}"));
                    return;
                }
            }
        }
        if variants.iter().chain(&seconds).all(Option::is_none) {
            self.fine.push(place);
            return;
        }
        let index = self.texts.len();
        self.by_hash.entry(hash(&original)).or_default().push(index);
        self.longest = self.longest.max(original.len());
        let second = second.then_some(seconds);
        self.texts.push(Rewritten { language: language_folder.to_string(), place, original, variants, second });
    }

    /// How many messages change.
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// The messages left as they are, and why: not in the player's files, or not as expected.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    /// The messages the table says are fine as the game has them, by place.
    pub fn fine(&self) -> &[String] {
        &self.fine
    }

    /// The most units a message that changes has: a longer text is none of them.
    pub fn longest(&self) -> usize {
        self.longest
    }

    /// Which of the messages that change `text` is (its units up to the terminator).
    pub fn find(&self, text: &[u16]) -> Option<usize> {
        self.by_hash.get(&hash(text))?.iter().copied().find(|&i| self.texts[i].original == text)
    }

    /// What message `index` says for `class`: None where that is what the game has.
    pub fn variant(&self, index: usize, class: Class) -> Option<&[u16]> {
        self.texts.get(index)?.variants[class.index()].as_deref()
    }

    /// Whether message `index` speaks to the second player: while there is one, it is that
    /// player's text ([`Rewrites::second_variant`]) that is shown.
    pub fn for_second(&self, index: usize) -> bool {
        self.texts.get(index).is_some_and(|t| t.second.is_some())
    }

    /// What message `index`, which speaks to the second player, says to that player on `class`
    /// (with that player's pictures): None where that is what the game has.
    pub fn second_variant(&self, index: usize, class: Class) -> Option<&[u16]> {
        self.texts.get(index)?.second.as_ref()?[class.index()].as_deref()
    }

    /// Every message that changes, as the game has it and for each kind of controller, with its
    /// codes written out (a development aid; it holds the game's text).
    pub fn dump(&self) -> String {
        // Pictures as `@` (the remote's), `<n>`; the colour the game picks out directions with as
        // `‹ ›`; furigana as `⟨reading⟩` before the kanji.
        let show = |units: &[u16]| -> String {
            let Some(pieces) = pieces(units) else { return String::from("(cut short)") };
            pieces
                .iter()
                .map(|p| match p {
                    Piece::Char(NEWLINE) => "\n        ".to_string(),
                    Piece::Char(c) => String::from_utf16_lossy(&[*c]),
                    p if p.is_remote() => "@".to_string(),
                    Piece::Code(u) if p.code().is_some_and(|(g, _)| g == PICTURES) => format!("<{}>", u[2]),
                    Piece::Code(u) if p.ruby_base().is_some() => format!("⟨{}⟩", String::from_utf16_lossy(&u[6..])),
                    p if p.is_page() => "\n        ~~\n        ".to_string(),
                    p if p.colour_of() == Some(OWN_COLOUR) => "›".to_string(),
                    p if p.colour_of().is_some() => "‹".to_string(),
                    Piece::Code(u) => format!("{{{}}}", u.iter().skip(1).map(|x| format!("{x:x}")).collect::<Vec<_>>().join(".")),
                })
                .collect()
        };
        let mut out = String::new();
        for text in &self.texts {
            out += &format!("{} ({})\n  wii:  {}\n", text.place, text.language, show(&text.original));
            for class in Class::ALL {
                let shown = text.variants[class.index()].as_deref().map_or_else(|| "(the same)".to_string(), show);
                out += &format!("  {:<5} {}\n", format!("{}:", class.name()), shown);
            }
            for class in Class::ALL.into_iter().filter(|_| text.second.is_some()) {
                let theirs = text.second.as_ref().and_then(|s| s[class.index()].as_deref());
                let shown = theirs.map_or_else(|| "(the same)".to_string(), show);
                out += &format!("  {:<12} {}\n", format!("2P {}:", class.name()), shown);
            }
        }
        for fine in &self.fine {
            out += &format!("fine as it is: {fine}\n");
        }
        for skipped in &self.skipped {
            out += &format!("left as it is: {skipped}\n");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::table::{change, Edit::*, Language, Version, SECOND_PLAYER};
    use super::*;

    /// A text from a string where `@` is the remote's picture, `%` the page break, `<` a colour
    /// code for colour 1 and `>` one back to the text's own colour.
    fn text(s: &str) -> Vec<Piece> {
        s.chars()
            .flat_map(|c| match c {
                '@' => vec![Piece::picture(REMOTE_PICTURE)],
                '%' => vec![Piece::Code(vec![CODE, PAGE.0, PAGE.1, 0])],
                '<' => vec![Piece::colour(1)],
                '>' => vec![Piece::colour(OWN_COLOUR)],
                c => {
                    let mut buf = [0u16; 2];
                    c.encode_utf16(&mut buf).iter().map(|&u| Piece::Char(u)).collect()
                }
            })
            .collect()
    }

    /// The same written back, with `S` for the stick's picture, `C` the cursor's, `P` the pad's,
    /// `{n}` any other colour and `%` a page break.
    fn show(pieces: &[Piece]) -> String {
        pieces
            .iter()
            .map(|p| match p {
                Piece::Char(c) => String::from_utf16_lossy(&[*c]),
                p if p.is_remote() => "@".into(),
                p if *p == Piece::picture(STICK_PICTURE) => "S".into(),
                p if *p == Piece::picture(CURSOR_PICTURE) => "C".into(),
                p if *p == Piece::picture(PAD_PICTURE) => "P".into(),
                p if p.is_page() => "%".into(),
                p if p.colour_of() == Some(1) => "<".into(),
                p if p.colour_of() == Some(OWN_COLOUR) => ">".into(),
                p => format!("{{{}}}", p.colour_of().unwrap_or(0xDEAD)),
            })
            .collect()
    }

    fn apply(s: &str, change: Change, class: Class) -> Result<String, &'static str> {
        rewrite(&text(s), change, Dialect::ENGLISH, class).map(|p| show(&p))
    }

    #[test]
    fn english_co_op_prompts_leave_room_beside_the_replaced_icon() {
        for (label, example) in [("Tico061", "Use a @ here.\nMore instructions @"), ("Meister_10EventTalk_Flow000", "Use a @ here.\nMore instructions.")] {
            let target = TARGETS.iter().find(|t| t.label == label).unwrap();
            let Says::Edits(change) = target.says(Dialect::ENGLISH) else { panic!("no edits for {label}") };
            let result = apply(example, change, Class::Pad).unwrap();
            assert!(result.starts_with("Use a pad here.\n"), "{label}: {result}");
            assert_eq!(result.lines().count(), 2);
        }
    }

    #[test]
    fn the_second_players_messages_show_that_players_pictures() {
        use crate::prompts::Wii;
        // "Press A, shoot with B, shake the remote", and a remote by name before it all.
        let mut pieces = text("With another @, press ");
        pieces.push(Piece::picture(A_PICTURE));
        pieces.extend(text(", shoot with "));
        pieces.push(Piece::picture(B_PICTURE));
        pieces.extend(text(", shake @."));
        let original = units(&pieces);
        let edits: &'static [Edit] = &[Picture(1, "controller")];
        let mut rewrites = Rewrites::default();
        rewrites.add("UsEnglish", "for two".into(), original.clone(), Says::Edits(change(2, edits)), Dialect::ENGLISH, true);
        rewrites.add("UsEnglish", "for one".into(), original.clone(), Says::Edits(change(2, edits)), Dialect::ENGLISH, false);
        assert_eq!(rewrites.len(), 2);
        let second = rewrites.find(&original).unwrap();
        assert!(rewrites.for_second(second) && !rewrites.for_second(1));
        let picture = |n: u16| Piece::picture(n);
        for class in Class::ALL {
            let theirs = pieces_of(rewrites.second_variant(second, class).unwrap());
            // The edit made, then A, B and the shake in the second player's pictures.
            assert!(show(&theirs).starts_with("With another controller, press "), "{}", show(&theirs));
            assert!(theirs.contains(&picture(Wii::SecondA.number())));
            assert!(theirs.contains(&picture(Wii::SecondB.number())));
            assert!(theirs.contains(&picture(Wii::SecondShake.number())));
            assert!(!theirs.iter().any(|p| p.is_remote() || *p == picture(A_PICTURE) || *p == picture(B_PICTURE)));
            // For the first player (no second player there): the first player's pictures.
            let first = pieces_of(rewrites.variant(second, class).unwrap());
            assert!(first.contains(&picture(A_PICTURE)) && first.iter().filter(|p| p.is_remote()).count() == 1);
            assert_eq!(rewrites.second_variant(1, class), None);
        }
        // One with nothing to change for the first player still changes for the second.
        let mut only_buttons = text("Press ");
        only_buttons.push(Piece::picture(A_PICTURE));
        let mut rewrites = Rewrites::default();
        rewrites.add("UsEnglish", "button".into(), units(&only_buttons), Says::Same(0), Dialect::ENGLISH, true);
        assert_eq!(rewrites.len(), 1);
        assert_eq!(rewrites.variant(0, Class::Pad), None);
        assert_eq!(pieces_of(rewrites.second_variant(0, Class::Pad).unwrap()).last(), Some(&picture(Wii::SecondA.number())));
    }

    fn pieces_of(units: &[u16]) -> Vec<Piece> {
        pieces(units).unwrap()
    }

    #[test]
    fn a_picture_becomes_another_picture_or_words() {
        let edits: &'static [Edit] = &[Picture(2, "{stick}")];
        assert_eq!(apply("Wave @ high, then swing @ low!", change(2, edits), Class::Pad).unwrap(), "Wave @ high, then swing S low!");
        let words: &'static [Edit] = &[Picture(1, "{pointer}")];
        assert_eq!(apply("Look up with @.", change(1, words), Class::Pad).unwrap(), "Look up with the right stick.");
        assert_eq!(apply("Look up with @.", change(1, words), Class::Keys).unwrap(), "Look up with the mouse.");
        assert_eq!(apply("Look up with @.", change(1, words), Class::Vr).unwrap(), "Look up with the controller.");
        // The article goes too where asked.
        let article: &'static [Edit] = &[PictureAndWordBefore(1, "{pointer}")];
        assert_eq!(apply("Look up with the @.", change(1, article), Class::Keys).unwrap(), "Look up with the mouse.");
        // Never the last word of the page before.
        assert!(apply("Look up!%@ there.", change(1, article), Class::Keys).is_err());
    }

    #[test]
    fn a_message_not_as_expected_is_left_alone() {
        let edits: &'static [Edit] = &[Picture(1, "{stick}")];
        assert!(apply("No pictures here.", change(1, edits), Class::Pad).is_err());
        assert!(apply("Two @ and @.", change(1, edits), Class::Pad).is_err());
        assert!(apply("A Wii Remot.", change(0, &[Name(1, "x")]), Class::Pad).is_err());
        // Two edits over the same words.
        let overlapping: &'static [Edit] = &[Picture(1, "x"), Clause { picture: 1, more: 0, put: "y" }];
        assert_eq!(apply("Hop @ now!", change(1, overlapping), Class::Pad), Err("two changes overlap"));
    }

    #[test]
    fn a_clause_is_replaced_from_the_punctuation_before_it_to_that_after() {
        let edits: &'static [Edit] = &[Clause { picture: 1, more: 0, put: "Tilt {stick} [up]!" }];
        // From the start, after a sentence, after a comma, after a page break.
        assert_eq!(apply("Raise @ high! Then go.", change(1, edits), Class::Pad).unwrap(), "Tilt S {3}up>! Then go.");
        assert_eq!(apply("Now! Raise @ high!? Go.", change(1, edits), Class::Pad).unwrap(), "Now! Tilt S {3}up>! Go.");
        assert_eq!(apply("So, raise @ high, then go.", change(1, edits), Class::Pad).unwrap(), "So, Tilt S {3}up>! then go.");
        assert_eq!(apply("Hello%\nRaise @ high...", change(1, edits), Class::Pad).unwrap(), "Hello%\nTilt S {3}up>!");
        // A further clause with it.
        let two: &'static [Edit] = &[Clause { picture: 1, more: 1, put: "Drop {stick}!" }];
        assert_eq!(apply("Hold @ up! Hold it there! Up!", change(1, two), Class::Pad).unwrap(), "Drop S! Up!");
        // A clause that runs to the end of the text without punctuation is not taken.
        assert!(apply("Raise @ high", change(1, edits), Class::Pad).is_err());
    }

    #[test]
    fn colours_go_on_as_they_were_around_a_change() {
        let edits: &'static [Edit] = &[Clause { picture: 1, more: 0, put: "Tilt {stick} [up]!" }];
        // The clause ends in colour 1: what follows stays in it.
        assert_eq!(apply("Raise @ <high! More.>", change(1, edits), Class::Pad).unwrap(), "Tilt S {3}up>!< More.>");
        // Begun in colour 1: the emphasis goes back to it.
        assert_eq!(apply("<Now, raise @ high!", change(1, edits), Class::Pad).unwrap(), "<Now, Tilt S {3}up<!");
    }

    #[test]
    fn the_remotes_name_is_replaced_or_taken_out_with_a_space() {
        let named: &'static [Edit] = &[Name(1, "controller")];
        assert_eq!(apply("Two Wii Remotes, two players.", change(0, named), Class::Pad).unwrap(), "Two controllers, two players.");
        let gone: &'static [Edit] = &[Name(1, "")];
        assert_eq!(apply("Shake the @ Wii Remote to go.", change(1, gone), Class::Pad).unwrap(), "Shake the @ to go.");
        assert_eq!(apply("Shake the\nWii Remote @ to go.", change(1, gone), Class::Pad).unwrap(), "Shake the\n@ to go.");
        assert_eq!(apply("Shake the Wii Remote.", change(0, gone), Class::Pad).unwrap(), "Shake the.");
        let with_article: &'static [Edit] = &[NameAndWordBefore(1, "")];
        assert_eq!(apply("Shake <the Wii Remote >@ now.", change(1, with_article), Class::Pad).unwrap(), "Shake <>@ now.");
        let no_article: &'static [Edit] = &[Name(1, ""), WordBeforePicture(1, "")];
        assert_eq!(apply("<Shake the> @ <Wii Remote >to go.", change(1, no_article), Class::Pad).unwrap(), "<Shake> @ <>to go.");
        assert!(apply("@ Wii Remote to go.", change(1, no_article), Class::Pad).is_err());
    }

    #[test]
    fn the_nunchuks_stick_is_its_name_and_the_four_words_before() {
        let edits: &'static [Edit] = &[NunchukStick(1, "{stick}")];
        assert_eq!(apply("Do not touch the Round Knob of\nthe Nunchuk now.", change(0, edits), Class::Pad).unwrap(), "Do not touch the S now.");
        assert!(apply("A Nunchuk.", change(0, edits), Class::Pad).is_err());
    }

    #[test]
    fn lines_made_wider_than_the_widest_go_on_the_next_line() {
        let edits: &'static [Edit] = &[Picture(1, "controller")];
        // The widest line is 18 wide (a picture is two): the second is made 26 wide, so its
        // last words go to the next line, which grows to take them.
        let changed = apply("A friend with\nan @ can come in!\nGo on.", change(1, edits), Class::Pad).unwrap();
        assert_eq!(changed, "A friend with\nan controller can\ncome in! Go on.");
        // The last line of a page gets a new line after it; the next page is not touched.
        let changed = apply("Hey there you\nor @ with others!%\nHey.", change(1, edits), Class::Pad).unwrap();
        assert_eq!(changed, "Hey there you\nor controller with\nothers!%\nHey.");
        // A page is not made longer than four lines: the line is left wider instead.
        let four = "A friend with\nan @ can come\nin here and\nplay with you!";
        assert_eq!(apply(four, change(1, edits), Class::Pad).unwrap(), "A friend with\nan controller can come\nin here and\nplay with you!");
        // A message of one line is never broken.
        assert_eq!(apply("Point @ there.", change(1, edits), Class::Pad).unwrap(), "Point controller there.");
    }

    #[test]
    fn templates_have_pictures_colours_and_the_words_for_the_pointer() {
        let french = Dialect { language: Language::French, version: Version::America };
        let t = template("[Move] {cursor} with {pointer}, {pad}{stick}", french, Class::Keys, Some(1));
        assert_eq!(show(&t), "{3}Move< C with la souris, PS");
        let t = template("ñ", Dialect { language: Language::Spanish, version: Version::America }, Class::Vr, None);
        assert_eq!(t, vec![Piece::Char('ñ' as u16)]);
    }

    #[test]
    fn the_second_players_messages_are_all_targets() {
        for (file, label) in SECOND_PLAYER {
            assert!(TARGETS.iter().any(|t| t.file == file && t.label == label), "{file} {label}");
        }
    }

    /// Every language of every version the table has rows for.
    const DIALECTS: [(Language, Version); 11] = [
        (Language::English, Version::America),
        (Language::French, Version::America),
        (Language::Spanish, Version::America),
        (Language::English, Version::Europe),
        (Language::French, Version::Europe),
        (Language::Spanish, Version::Europe),
        (Language::German, Version::Europe),
        (Language::Italian, Version::Europe),
        (Language::Japanese, Version::Japan),
        (Language::Chinese, Version::Asia),
        (Language::English, Version::Europe),
    ];

    /// What a template or a search is written in has to be made only of what the program knows:
    /// no marker left over as letters.
    fn well_formed(words: &str, dialect: Dialect) -> bool {
        Class::ALL.into_iter().all(|class| !template(words, dialect, class, None).iter().any(|p| p.is('{') || p.is('}')))
    }

    #[test]
    fn every_target_says_something_in_each_language_and_its_edits_are_well_formed() {
        for target in TARGETS {
            for (language, version) in DIALECTS {
                let dialect = Dialect { language, version };
                let Says::Edits(change) = target.says(dialect) else { continue };
                // One with no edits is said to be fine as it is (`Says::Same`), not left empty.
                assert!(!change.edits.is_empty(), "{} {:?}", target.label, dialect);
                for edit in change.edits {
                    let (picture, words): (Option<usize>, &[&str]) = match *edit {
                        Picture(n, put) | PictureAndWordBefore(n, put) | WordBeforePicture(n, put) => (Some(n), &[put][..]),
                        Clause { picture, put, .. } | Tail { picture, put } => (Some(picture), &[put][..]),
                        Name(_, put) | NameAndWordBefore(_, put) | NunchukStick(_, put) | Whole(put) => (None, &[put][..]),
                        Text(_, find, put) => (None, &[find, put][..]),
                    };
                    if let Some(n) = picture {
                        assert!(n >= 1 && n <= change.pictures, "{} {:?}: picture {n} of {}", target.label, dialect, change.pictures);
                    }
                    for words in words {
                        assert!(well_formed(words, dialect), "{} {:?}: {words}", target.label, dialect);
                    }
                }
            }
        }
    }

    #[test]
    fn a_folder_is_a_language_of_a_version() {
        let of = |folder| Dialect::of_folder(folder).map(|d| (d.language, d.version));
        assert_eq!(of("UsEnglish"), Some((Language::English, Version::America)));
        assert_eq!(of("EuFrench"), Some((Language::French, Version::Europe)));
        assert_eq!(of("EuGerman"), Some((Language::German, Version::Europe)));
        assert_eq!(of("EuItalian"), Some((Language::Italian, Version::Europe)));
        assert_eq!(of("JpJapanese"), Some((Language::Japanese, Version::Japan)));
        assert_eq!(of("AsTradChinese"), Some((Language::Chinese, Version::Asia)));
        // Europe's Dutch files are Europe's English text.
        assert_eq!(of("EuDutch"), Some((Language::English, Version::Europe)));
        assert_eq!(of("UsKlingon"), None);
        assert_eq!(of("X"), None);
    }

    #[test]
    fn europe_says_what_it_differs_in_and_what_it_does_not_is_americas() {
        let target = TARGETS.iter().find(|t| t.label == "GliBirdTutorial_Flow001").unwrap();
        let says = |language, version| match target.says(Dialect { language, version }) {
            Says::Edits(change) => Some(change.edits.len()),
            _ => None,
        };
        // Spanish has one edit in both; French has its own in Europe, whose text is another.
        assert_eq!(says(Language::Spanish, Version::America), says(Language::Spanish, Version::Europe));
        let put = |version| match target.says(Dialect { language: Language::French, version }) {
            Says::Edits(change) => match change.edits[0] {
                Clause { more, .. } => more,
                _ => unreachable!(),
            },
            _ => unreachable!(),
        };
        assert_eq!((put(Version::America), put(Version::Europe)), (1, 2));
    }

    fn japanese(s: &str, change: Change, class: Class) -> Result<String, &'static str> {
        let dialect = Dialect { language: Language::Japanese, version: Version::Japan };
        rewrite(&text(s), change, dialect, class).map(|p| show(&p))
    }

    #[test]
    fn japanese_and_chinese_are_cut_at_their_own_marks_and_have_no_spaces() {
        // The full-width marks end a clause; so does a row of middle dots, one does not.
        let edits: &'static [Edit] = &[Clause { picture: 1, more: 0, put: "{stick}をたおして!" }];
        assert_eq!(japanese("まず、@をふる。つぎ!", change(1, edits), Class::Pad).unwrap(), "まず、Sをたおして!つぎ!");
        assert_eq!(japanese("むけて・・・つぎ@ふれ!", change(1, edits), Class::Pad).unwrap(), "むけて・・・Sをたおして!");
        assert_eq!(japanese("ほ・し@ふれ！", change(1, edits), Class::Pad).unwrap(), "Sをたおして!");
        assert_eq!(japanese("つぎは@をふって…つぎ。", change(1, edits), Class::Pad).unwrap(), "Sをたおして!つぎ。");
        // A text with no mark after the picture: only `Tail` takes it, to its end.
        assert!(japanese("じゃ @をふれ", change(1, edits), Class::Pad).is_err());
        let tail: &'static [Edit] = &[Tail { picture: 1, put: "はなせ" }];
        assert_eq!(japanese("よし。じゃ @をふれ", change(1, tail), Class::Pad).unwrap(), "よし。はなせ");
        assert_eq!(japanese("じゃ @をふれ%つぎ", change(1, tail), Class::Pad).unwrap(), "はなせ%つぎ");
        // The name of the remote, with the colours it is split by, comes out with nothing beside it.
        let name: &'static [Edit] = &[Name(1, "")];
        let mut pieces = text("@Wii");
        pieces.push(Piece::colour(2));
        pieces.extend(text("リモコンをふる"));
        let dialect = Dialect { language: Language::Japanese, version: Version::Japan };
        let changed = rewrite(&pieces, change(1, name), dialect, Class::Pad).unwrap();
        // What the name was coloured with goes on after the place it was.
        assert_eq!(show(&changed), "@{2}をふる");
    }

    #[test]
    fn furigana_are_made_for_kanji_and_are_never_cut_by_a_line() {
        let dialect = Dialect { language: Language::Japanese, version: Version::Japan };
        let made = template("{ruby:左右:さゆう}に", dialect, Class::Pad, None);
        // The code (its kanji's bytes, its reading's bytes, the reading), then the kanji.
        assert_eq!(made[0], Piece::Code(vec![CODE, 0, 0, 10, 4, 6, 0x3055, 0x3086, 0x3046]));
        assert_eq!(made.len(), 4);
        assert_eq!(pieces(&units(&made)).unwrap(), made);
        // Pieces of a line are not cut between the kanji and their furigana, nor before a mark.
        let line = [text("あいうえお"), made.clone(), text("、おわり")].concat();
        let ruby = ruby_spans(&line);
        let at = |i| break_before(&line, i, false, &ruby);
        assert!(at(5).is_some(), "before the furigana, whole");
        assert!(at(6).is_none() && at(7).is_none(), "inside their kanji");
        assert!(at(8).is_some(), "after them");
        assert!(at(9).is_none(), "before a comma");
        assert!(at(10) > at(8), "after a comma is a better place than the middle of a word");
        // Spaces are the only places for the languages that have them.
        assert_eq!(break_before(&text("a b"), 1, true, &[]), Some(1));
        assert_eq!(break_before(&text("ab"), 1, true, &[]), None);
    }

    #[test]
    fn lines_of_japanese_that_run_over_are_broken_at_the_best_place_that_fits() {
        let dialect = Dialect { language: Language::Japanese, version: Version::Japan };
        let wrapped = |original: &str, changed: &str| show(&wrap(&text(original), text(changed), dialect));
        let (one, two) = ("あいうえお\nかきくけこさしすせそ", "あいうえお\nかきくけこさしすせそ");
        // The widest line is 20 wide (ten full-width letters); one letter more is let be, two
        // are broken before.
        assert_eq!(wrapped(one, "あいうえお\nかきくけこさしすせそた"), "あいうえお\nかきくけこさしすせそた");
        assert_eq!(wrapped(two, "あいうえお\nかきくけこさしすせそたち"), "あいうえお\nかきくけこさしすせそ\nたち");
        // At a comma or a space rather than between letters.
        assert_eq!(wrapped(one, "あいうえお\nかきく、けこさしすせそたち"), "あいうえお\nかきく、\nけこさしすせそたち");
        assert_eq!(wrapped(one, "あいうえお\nかき くけこさしすせそたち"), "あいうえお\nかき\nくけこさしすせそたち");
        // What is broken off joins the next line of its page.
        assert_eq!(
            wrapped("あいうえお\nかきくけこさしすせそ\nつ", "あいうえお\nかきくけこさしすせそたち\nつ"),
            "あいうえお\nかきくけこさしすせそ\nたちつ"
        );
    }

    #[test]
    fn words_to_find_may_have_pictures_codes_between_and_line_breaks_for_spaces() {
        let edits: &'static [Edit] = &[Text(1, "the {remote} Wii Remote", "{stick}")];
        let mut pieces = text("Shake the");
        pieces.push(Piece::Char(NEWLINE));
        pieces.push(Piece::picture(REMOTE_PICTURE));
        pieces.extend(text(" Wii"));
        pieces.push(Piece::colour(1));
        pieces.extend(text(" Remote now."));
        // The colour code that was inside the words goes on after the place they were.
        assert_eq!(show(&rewrite(&pieces, change(1, edits), Dialect::ENGLISH, Class::Pad).unwrap()), "Shake S< now.");
        // Not there: the change is not made.
        assert!(apply("Shake the Wii Remote", change(0, edits), Class::Pad).is_err());
    }

    /// With the game's files: every message in the table, in every language the version has, is
    /// found and either changed or said to be fine as it is. Without them, nothing is checked.
    #[test]
    fn every_message_in_the_game_files_is_rewritten_or_said_to_be_fine() {
        for folder in crate::gamefiles::test_games() {
            let Some(game) = GameDir::locate(&folder) else { continue };
            let dialects = game.folders_in("LocalizeData").iter().filter_map(|f| Dialect::of_folder(f)).count();
            let rewrites = Rewrites::read(&game);
            eprintln!(
                "{}: {} languages, {} messages changed, {} fine as they are",
                folder.display(),
                dialects,
                rewrites.len(),
                rewrites.fine().len()
            );
            assert_eq!(rewrites.skipped(), &[] as &[String], "{}", folder.display());
            assert_eq!(rewrites.len() + rewrites.fine().len(), dialects * TARGETS.len(), "{}", folder.display());
        }
    }

    #[test]
    fn the_players_messages_are_read_and_known_by_their_text() {
        use crate::formats::encode::rarc_build;
        use crate::formats::msbt::tests::build_units;
        let root = std::env::temp_dir().join(format!("sb4-look-messages-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |rel: &str, bytes: Vec<u8>| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let mut boot = vec![0u8; 0x60];
        boot[..6].copy_from_slice(sb4_settings::GAME_ID.as_bytes());
        put("sys/boot.bin", boot);
        put("sys/main.dol", b"x".to_vec());
        for folder in ["LayoutData", "ObjectData"] {
            std::fs::create_dir_all(root.join("files").join(folder)).unwrap();
        }
        // The off-screen notice, made up: one picture, in English and in Spanish; and one with
        // a picture too many, which is left alone.
        let notice = units(&text("Aim at it with @."));
        let notice_es = units(&text("Apunta con el @."));
        let wrong = units(&text("Rock @ and @!"));
        for (folder, notice) in [("UsEnglish", &notice), ("UsSpanish", &notice_es)] {
            let layout = build_units(&[("PointerGuidance_Frame0", vec![0x41]), ("PointerGuidance_Frame1", notice.clone())]);
            put(&format!("files/LocalizeData/{folder}/MessageData/LayoutMessage.arc"), rarc_build("LayoutMessage", &[("Layout_PointerGuidance.msbt", layout)]));
            let system = build_units(&[("InformationObserverRock", wrong.clone())]);
            put(&format!("files/LocalizeData/{folder}/MessageData/SystemMessage.arc"), rarc_build("SystemMessage", &[("InformationMessage.msbt", system)]));
        }
        let game = GameDir::locate(&root).unwrap();
        let rewrites = Rewrites::read(&game);
        assert_eq!(rewrites.len(), 2);
        let index = rewrites.find(&notice).expect("the notice is known by its text");
        let show_units = |u: &[u16]| show(&pieces(u).unwrap());
        assert_eq!(show_units(rewrites.variant(index, Class::Pad).unwrap()), "Aim at it with the right stick.");
        assert_eq!(show_units(rewrites.variant(index, Class::Keys).unwrap()), "Aim at it with the mouse.");
        let spanish = rewrites.find(&notice_es).unwrap();
        assert_eq!(show_units(rewrites.variant(spanish, Class::Vr).unwrap()), "Apunta con el control.");
        assert_eq!(rewrites.longest(), notice.len().max(notice_es.len()));
        // Not one of them: another text, or the same text cut short.
        assert_eq!(rewrites.find(&wrong), None);
        assert_eq!(rewrites.find(&notice[..notice.len() - 1]), None);
        // What was left alone, and why: the rock message's pictures, and every message whose
        // archive the made-up game does not have.
        assert!(rewrites.skipped().iter().any(|s| s.contains("InformationObserverRock: not the number")));
        assert!(rewrites.skipped().iter().any(|s| s.contains("Tico000: not found")));
        assert!(rewrites.dump().contains("gamepad: Aim at it with the right stick."));
        let _ = std::fs::remove_dir_all(&root);
    }
}
