//! Who stands on the loading screen: the player's own character, and four more.

use sb4_settings::Character;

/// Whose pictures there are, in the order they are picked in.
pub const POSED: [(Character, &str); 9] = [
    (Character::Mario, "mario.png"),
    (Character::Luigi, "luigi.png"),
    (Character::Peach, "peach.png"),
    (Character::Toad, "toad.png"),
    (Character::Yoshi, "yoshi.png"),
    (Character::Rosalina, "rosalina.png"),
    (Character::Daisy, "daisy.png"),
    (Character::Wario, "wario.png"),
    (Character::Waluigi, "waluigi.png"),
];

/// The one in the middle, then the two at its sides and the two further out, of those there are pictures of.
/// Which four they are goes by who is in the middle, so that everyone is seen with one or another.
pub fn line_up(hero: Character, there: &[Character]) -> [Option<Character>; 5] {
    let hero = if there.contains(&hero) { hero } else { Character::Mario };
    let others: Vec<Character> = there.iter().copied().filter(|&character| character != hero).collect();
    let first = if others.len() > 4 { usize::from(hero.number()) * 3 } else { 0 };
    let other = |i: usize| (!others.is_empty()).then(|| others[(first + i) % others.len()]);
    [there.contains(&hero).then_some(hero), other(0), other(1), other(2), other(3)]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Character; 9] = [
        Character::Mario,
        Character::Luigi,
        Character::Peach,
        Character::Toad,
        Character::Yoshi,
        Character::Rosalina,
        Character::Daisy,
        Character::Wario,
        Character::Waluigi,
    ];

    #[test]
    fn everyone_is_seen_with_one_hero_or_another() {
        for character in ALL {
            assert_eq!(line_up(character, &ALL)[0], Some(character));
            assert!(ALL.iter().any(|&hero| line_up(hero, &ALL)[1..].contains(&Some(character))), "{character:?}");
        }
    }

    #[test]
    fn nobody_stands_there_twice() {
        for hero in ALL {
            let mut crew = line_up(hero, &ALL).to_vec();
            crew.dedup();
            assert!((0..5).all(|i| !crew[i + 1..].contains(&crew[i])), "{crew:?}");
        }
    }

    #[test]
    fn a_character_with_no_picture_leaves_the_middle_to_mario() {
        assert_eq!(line_up(Character::Chimp, &ALL)[0], Some(Character::Mario));
        assert_eq!(line_up(Character::Chimp, &[]), [None; 5]);
    }
}
