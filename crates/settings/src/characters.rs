//! Who the player can be: their names, looks and moves. Mario's own actor runs underneath each of
//! them; a character changes how he is drawn and a few of his movement values.

use serde::{Deserialize, Serialize};

/// In the order of their numbers in the online messages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Character {
    #[default]
    Mario,
    Luigi,
    Wario,
    Waluigi,
    Toad,
    PrincessLuigi,
    Peach,
    Rosalina,
    Chimp,
    Yoshi,
    Daisy,
    Custom1,
    Custom2,
    Custom3,
    Custom4,
}

/// What a player's icon shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Portrait {
    pub character: Character,
    /// For Toad alone.
    pub toad: ToadColour,
    /// For Yoshi alone.
    pub yoshi: YoshiColour,
}

impl Portrait {
    /// The same picture without the colours of characters it is not of.
    pub fn plain(self) -> Portrait {
        let toad = if self.character == Character::Toad { self.toad } else { ToadColour::default() };
        let yoshi = if self.character == Character::Yoshi { self.yoshi } else { YoshiColour::default() };
        Portrait { toad, yoshi, ..self }
    }
}

impl From<Character> for Portrait {
    fn from(character: Character) -> Portrait {
        Portrait { character, ..Portrait::default() }
    }
}

/// How a character moves, as multiples of the game's own values. The height of a jump does not follow
/// its speed evenly: a held jump keeps rising.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moves {
    pub run: f32,
    pub ground_pound: f32,
    pub jump: f32,
    pub turn: f32,
}

const USUAL: Moves = Moves { run: 1.0, ground_pound: 1.0, jump: 1.0, turn: 1.0 };

/// The colour of Toad's spots and vest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToadColour {
    #[default]
    Red,
    Blue,
    Yellow,
    Green,
    Purple,
}

impl ToadColour {
    pub const ALL: [Self; 5] = [Self::Red, Self::Blue, Self::Yellow, Self::Green, Self::Purple];

    pub fn number(self) -> u8 {
        self as u8
    }

    /// Red for a number nobody has.
    pub fn numbered(number: u8) -> Self {
        Self::ALL.get(usize::from(number)).copied().unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Blue => "Blue",
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Purple => "Purple",
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Red => [220, 30, 30],
            Self::Blue => [40, 90, 230],
            Self::Yellow => [245, 205, 30],
            Self::Green => [50, 175, 60],
            Self::Purple => [140, 60, 200],
        }
    }
}

/// The colour of every Yoshi the player rides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YoshiColour {
    #[default]
    Green,
    Red,
    Blue,
    Yellow,
    Pink,
    LightBlue,
    Purple,
    Orange,
    Black,
    White,
    Fire,
    Cyan,
    Olive,
}

impl YoshiColour {
    pub const ALL: [Self; 13] = [
        Self::Green,
        Self::Red,
        Self::Blue,
        Self::Yellow,
        Self::Pink,
        Self::LightBlue,
        Self::Purple,
        Self::Orange,
        Self::Black,
        Self::White,
        Self::Fire,
        Self::Cyan,
        Self::Olive,
    ];

    pub fn number(self) -> u8 {
        self as u8
    }

    /// Green for a number nobody has.
    pub fn numbered(number: u8) -> Self {
        Self::ALL.get(usize::from(number)).copied().unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Green => "Green",
            Self::Red => "Red",
            Self::Blue => "Blue",
            Self::Yellow => "Yellow",
            Self::Pink => "Pink",
            Self::LightBlue => "Light blue",
            Self::Purple => "Purple",
            Self::Orange => "Orange",
            Self::Black => "Black",
            Self::White => "White",
            Self::Fire => "Fire",
            Self::Cyan => "Cyan",
            Self::Olive => "Olive",
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Green => [51, 171, 45],
            Self::Red => [232, 44, 40],
            Self::Blue => [44, 96, 236],
            Self::Yellow => [250, 214, 34],
            Self::Pink => [250, 124, 184],
            Self::LightBlue => [96, 202, 250],
            Self::Purple => [150, 74, 214],
            Self::Orange => [250, 142, 32],
            Self::Black => [54, 54, 62],
            Self::White => [246, 246, 246],
            Self::Fire => [238, 83, 22],
            Self::Cyan => [37, 245, 245],
            Self::Olive => [130, 138, 42],
        }
    }
}

impl Character {
    pub const ALL: [Self; 15] = [
        Self::Mario,
        Self::Luigi,
        Self::Wario,
        Self::Waluigi,
        Self::Toad,
        Self::PrincessLuigi,
        Self::Peach,
        Self::Rosalina,
        Self::Chimp,
        Self::Yoshi,
        Self::Daisy,
        Self::Custom1,
        Self::Custom2,
        Self::Custom3,
        Self::Custom4,
    ];

    /// Those the game can show, which the lists offer.
    pub const OFFERED: [Self; 11] = [
        Self::Mario,
        Self::Luigi,
        Self::Wario,
        Self::Waluigi,
        Self::Toad,
        Self::PrincessLuigi,
        Self::Peach,
        Self::Rosalina,
        Self::Chimp,
        Self::Yoshi,
        Self::Daisy,
    ];

    /// Their number in the online messages.
    pub fn number(self) -> u8 {
        self as u8
    }

    /// Mario for a number nobody has.
    pub fn numbered(number: u8) -> Self {
        Self::ALL.get(usize::from(number)).copied().unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mario => "Mario",
            Self::Luigi => "Luigi",
            Self::Wario => "Wario",
            Self::Waluigi => "Waluigi",
            Self::Toad => "Toad",
            Self::PrincessLuigi => "Princess Luigi",
            Self::Peach => "Peach",
            Self::Rosalina => "Rosalina",
            Self::Chimp => "Chimp",
            Self::Yoshi => "Yoshi",
            Self::Daisy => "Daisy",
            Self::Custom1 => "Custom 1",
            Self::Custom2 => "Custom 2",
            Self::Custom3 => "Custom 3",
            Self::Custom4 => "Custom 4",
        }
    }

    /// The line under their name in the list of characters.
    pub fn about(self) -> &'static str {
        match self {
            Self::Mario => "Mario, as the game has him.",
            Self::Luigi => "Luigi, as the game has him: his own model, voice and movement (higher jumps, slippery).",
            Self::Wario => "Wario: 8% faster, harder ground pound, slightly lower jumps.",
            Self::Waluigi => "Waluigi, with Luigi's moves underneath: 12% higher jumps.",
            Self::Toad => "Toad, Mario's moves on Toad's body: 18% faster and quicker turns, slightly lower jumps.",
            Self::PrincessLuigi => "Princess Luigi, Luigi in Peach's dress (model by KidpaddleetcieGlin, CC BY 4.0). Luigi's moves and voice; hold A after a jump to float.",
            Self::Peach => "Peach, Mario's moves on Peach's body. Hold A after a jump to float.",
            Self::Rosalina => "Rosalina, Mario's moves on Rosalina's body. She can spin again at once.",
            Self::Chimp => "The Chimp, Mario's moves on the Chimp's body.",
            Self::Yoshi => "Yoshi himself, in every stage. 2 switches B between his tongue and Star Bits.",
            Self::Daisy => "Daisy plays as Peach does: hold A after a jump to float.",
            _ => "",
        }
    }

    /// Luigi is the one underneath: his model, voice and moves.
    pub fn is_luigi_underneath(self) -> bool {
        matches!(self, Self::Luigi | Self::Waluigi | Self::PrincessLuigi)
    }

    /// The colour of their name tag, their line in the player list and their bubble.
    pub fn colour(self) -> [u8; 3] {
        match self {
            Self::Mario => [230, 50, 45],
            Self::Luigi => [40, 175, 70],
            Self::Wario => [245, 200, 30],
            Self::Waluigi => [120, 60, 170],
            Self::Toad => [60, 120, 230],
            Self::PrincessLuigi => [225, 110, 175],
            Self::Peach => [245, 130, 185],
            Self::Rosalina => [80, 205, 225],
            Self::Chimp => [150, 100, 60],
            Self::Yoshi => [90, 200, 60],
            Self::Daisy => [245, 150, 40],
            Self::Custom1 => [235, 90, 30],
            Self::Custom2 => [40, 190, 175],
            Self::Custom3 => [200, 70, 200],
            Self::Custom4 => [150, 150, 160],
        }
    }

    /// How tall they stand, Mario 1.
    pub fn height(self) -> f32 {
        match self {
            Self::Luigi => 1.10,
            Self::Wario => 1.05,
            Self::Waluigi => 1.30,
            Self::Toad => 0.70,
            Self::PrincessLuigi | Self::Peach => 1.25,
            Self::Rosalina => 1.45,
            Self::Daisy => 1.20,
            _ => 1.0,
        }
    }

    /// How high Mario's or Luigi's voice is played for them.
    pub fn voice_pitch(self) -> f32 {
        match self {
            Self::Wario => 0.78,
            Self::Waluigi => 0.92,
            Self::Toad => 1.22,
            Self::PrincessLuigi | Self::Rosalina => 1.12,
            Self::Peach => 1.30,
            Self::Chimp => 1.35,
            Self::Daisy => 1.25,
            _ => 1.0,
        }
    }

    pub fn moves(self) -> Moves {
        match self {
            Self::Wario => Moves { run: 1.08, ground_pound: 1.30, jump: 0.988, ..USUAL },
            Self::Waluigi => Moves { jump: 1.070, ..USUAL },
            Self::Toad => Moves { run: 1.18, jump: 1.046, turn: 1.25, ..USUAL },
            _ => USUAL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_number_is_its_characters() {
        for (number, character) in Character::ALL.into_iter().enumerate() {
            assert_eq!(usize::from(character.number()), number);
            assert_eq!(Character::numbered(number as u8), character);
        }
        assert_eq!(Character::numbered(200), Character::Mario);
    }

    #[test]
    fn names_and_colours_are_told_apart() {
        for (i, a) in Character::ALL.into_iter().enumerate() {
            for b in &Character::ALL[i + 1..] {
                assert!(a.label() != b.label() && a.colour() != b.colour(), "{a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn everyone_offered_is_described() {
        assert!(Character::OFFERED.iter().all(|c| !c.about().is_empty()));
    }
}
