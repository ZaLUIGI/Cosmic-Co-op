//! The textures whose material is told another way than [`crate::maps`] tells it from their name
//! and picture (`pbr.txt`): hand decisions, each from looking at the texture in the game with
//! the light traced. Listed by key, each with where it was seen and what was wrong, as
//! `reviewed.txt` lists the copies made another way.

use std::collections::HashMap;
use std::sync::OnceLock;

const LIST: &str = include_str!("pbr.txt");

/// What the list says of a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    /// No maps: a plain surface's numbers.
    Plain,
    /// No relief: a painted sheet whose lines came out engraved.
    Flat,
    /// A metal.
    Metal,
    /// It gives light of its own where its colour says so.
    Glows,
    /// Neither a metal nor a light, whatever its name says.
    Dull,
}

fn list() -> &'static HashMap<u64, Word> {
    static KEYS: OnceLock<HashMap<u64, Word>> = OnceLock::new();
    KEYS.get_or_init(|| parse(LIST))
}

/// The entries of a list in `pbr.txt`'s form: one texture per line, its key first, as 16 hex
/// digits, then its word; `#` starts a comment line. A line that says none of them is not an
/// entry.
fn parse(text: &str) -> HashMap<u64, Word> {
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let key = words.next().filter(|key| key.len() == 16)?;
            let word = match words.next()? {
                "plain" => Word::Plain,
                "flat" => Word::Flat,
                "metal" => Word::Metal,
                "glows" => Word::Glows,
                "dull" => Word::Dull,
                _ => return None,
            };
            Some((u64::from_str_radix(key, 16).ok()?, word))
        })
        .collect()
}

/// What the list says of the texture, if it lists it.
pub fn word(key: u64) -> Option<Word> {
    list().get(&key).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read_entry_by_entry() {
        let entries = parse(
            "# a comment\n0161a4658b2231e9 metal | A.arc Pipe | drawn as plastic\n\nshort flat\nzz61a4658b2231e9 flat not hex\n\
             00000000000000ff glows | B | c\n00000000000000aa shiny no such word\n00000000000000bb\n00000000000000cc dull | x | y\n",
        );
        assert_eq!(entries, HashMap::from([(0x0161_a465_8b22_31e9, Word::Metal), (0xff, Word::Glows), (0xcc, Word::Dull)]));
    }

    #[test]
    fn every_line_of_the_list_names_a_texture_once_and_says_what_it_is() {
        let lines: Vec<&str> = LIST.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).collect();
        assert_eq!(list().len(), lines.len(), "a line without a key or a word, or a key listed twice");
        // Each says where it was seen and what was wrong.
        for line in &lines {
            assert_eq!(line.matches(" | ").count(), 2, "{line}");
        }
        assert!(word(0).is_none());
    }
}
