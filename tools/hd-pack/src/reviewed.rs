//! The textures whose copy is made another way than the build's own rule would make it
//! (`reviewed.txt`): hand decisions, each from looking at the copy beside its original or in the
//! game. No measure the build takes tells a soft glow that should stay soft from a blurred shape
//! that should come out crisp (the texels are the same), so these are listed by key, each with
//! what was wrong with the rule's copy.

use std::collections::HashMap;
use std::sync::OnceLock;

const LIST: &str = include_str!("reviewed.txt");

/// How a listed texture's copy is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// No copy: the game reads the texture's texels as numbers, not as a picture, and a changed
    /// texel changes what it does with them.
    Leave,
    /// By the networks held close to the smooth enlargement (see [`crate::upscale::Make::Gentle`]).
    Gentle,
    /// The smooth enlargement alone (see [`crate::upscale::Make::Smooth`]).
    Smooth,
}

fn list() -> &'static HashMap<u64, Action> {
    static KEYS: OnceLock<HashMap<u64, Action>> = OnceLock::new();
    KEYS.get_or_init(|| parse(LIST))
}

/// The entries of a list in `reviewed.txt`'s form: one texture per line, its key first, as 16
/// hex digits, then `leave`, `gentle` or `smooth`; `#` starts a comment line. A line that says
/// none of them is not an entry.
fn parse(text: &str) -> HashMap<u64, Action> {
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let key = words.next().filter(|key| key.len() == 16)?;
            let action = match words.next()? {
                "leave" => Action::Leave,
                "gentle" => Action::Gentle,
                "smooth" => Action::Smooth,
                _ => return None,
            };
            Some((u64::from_str_radix(key, 16).ok()?, action))
        })
        .collect()
}

/// What the review says of the texture, if it lists it.
pub fn action(key: u64) -> Option<Action> {
    list().get(&key).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read_entry_by_entry() {
        let entries = parse(
            "# a comment\n0161a4658b2231e9 gentle soft-to-hard colour major | A.arc Glow | note\n\nshort leave\nzz61a4658b2231e9 leave not hex\n\
             00000000000000ff leave kind\n00000000000000aa keep no such action\n00000000000000bb\n00000000000000cc smooth x\n",
        );
        assert_eq!(entries, HashMap::from([(0x0161_a465_8b22_31e9, Action::Gentle), (0xff, Action::Leave), (0xcc, Action::Smooth)]));
    }

    #[test]
    fn every_line_of_the_list_names_a_texture_once_and_says_what_to_do() {
        let lines: Vec<&str> = LIST.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).collect();
        assert_eq!(list().len(), lines.len(), "a line without a key or an action, or a key listed twice");
        // Each says what was wrong and where it was seen.
        for line in &lines {
            assert_eq!(line.matches(" | ").count(), 2, "{line}");
        }
        assert!(action(0).is_none());
    }
}
