//! What each costume is made of, and how it differs from Mario's build.

use sb4_settings::{Character, ToadColour};

/// A model worn in Mario's place.
#[derive(Clone, Copy, Debug)]
pub struct Costume {
    /// Its file in `ObjectData`, and the one worn with a Fire Flower.
    pub archive: &'static str,
    pub fire: Option<&'static str>,
    pub size: f32,
    /// The colour animation the game starts on it.
    pub colours: Option<Colours>,
}

#[derive(Clone, Copy, Debug)]
pub enum Colours {
    /// Runs as it does for the game's own.
    Playing(&'static str),
    /// Toad's, held at the frame of his colour.
    Toads,
}

fn costume(archive: &'static str, size: f32) -> Costume {
    Costume { archive, fire: None, size, colours: None }
}

/// One of the costumes made for this, which have the star's colours.
fn made(archive: &'static str, size: f32) -> Costume {
    Costume { colours: Some(Colours::Playing(STAR_COLOURS)), ..costume(archive, size) }
}

/// The costumes to try for a character, best first; the later ones are the game's own models.
pub fn costumes(character: Character) -> Vec<Costume> {
    match character {
        Character::Wario => vec![made("Wario", 1.29)],
        Character::Waluigi => vec![made("Waluigi", 1.19)],
        Character::PrincessLuigi => vec![made("PlayerPrincessLuigi", 1.0)],
        Character::Daisy => vec![made("PlayerDaisy", 1.02)],
        Character::Toad => vec![Costume { colours: Some(Colours::Toads), ..costume("Kinopio", 1.27) }],
        Character::Chimp => vec![costume("ScoreAttackMan", 1.0)],
        Character::Peach => vec![Costume { fire: Some("PlayerPeachFire"), ..made("PlayerPeach", 1.05) }, costume("Peach", 0.81)],
        Character::Rosalina => vec![
            Costume { fire: Some("PlayerRosettaFire"), ..made("PlayerRosetta", 1.0) },
            // Without it she fades into the screen behind her.
            Costume { colours: Some(Colours::Playing("Normal")), ..costume("Rosetta", 0.81) },
        ],
        _ => Vec::new(),
    }
}

pub const TOAD_COLOURS: &str = "ColorChange";

/// How Rock Mario's helmet fits a costume: its size and where it sits on the head. None for those that are stone all over.
pub fn helmet(character: Character) -> Option<(f32, [f32; 3])> {
    Some(match character {
        Character::Wario => (1.32, [0.0, 2.0, -9.0]),
        Character::Waluigi => (0.85, [0.0, 2.0, -6.0]),
        Character::Peach => (1.0, [0.0, 8.0, -20.0]),
        Character::Rosalina => (1.15, [0.0, 6.0, -22.0]),
        Character::Daisy => (0.85, [0.0, 4.0, -17.0]),
        _ => return None,
    })
}

/// The Rainbow Star's colours, in the files of the costumes that are not the game's.
pub const STAR_COLOURS: &str = "Star";

/// Whose costume an archive is, and what it is for.
pub struct WornAs {
    pub character: Character,
    pub for_fire: bool,
    pub colours: Option<Colours>,
}

impl WornAs {
    pub fn is_toad(&self) -> bool {
        self.character == Character::Toad
    }

    pub fn has_star_colours(&self) -> bool {
        matches!(self.colours, Some(Colours::Playing(STAR_COLOURS)))
    }
}

pub fn worn_as(archive: &str) -> Option<WornAs> {
    Character::OFFERED.into_iter().find_map(|character| {
        let costume = costumes(character).into_iter().find(|c| c.archive == archive || c.fire == Some(archive))?;
        Some(WornAs { character, for_fire: costume.fire == Some(archive), colours: costume.colours })
    })
}

/// The frame of the game's animation that shows a colour.
pub fn toad_frame(colour: ToadColour) -> f32 {
    match colour {
        ToadColour::Blue => 0.0,
        ToadColour::Green => 1.0,
        ToadColour::Purple => 2.0,
        ToadColour::Red => 3.0,
        ToadColour::Yellow => 4.0,
    }
}

/// Half the size of the oval shadow they cast: across, high, and front to back.
pub fn shadow(character: Character) -> [f32; 3] {
    match character {
        Character::Wario => [46.0, 38.0, 36.0],
        Character::Waluigi => [26.0, 48.0, 21.0],
        Character::Rosalina => [49.0, 65.0, 45.0],
        Character::Toad => [33.0, 30.0, 30.0],
        Character::Chimp => [24.0, 30.0, 22.0],
        _ => [39.0, 52.0, 37.0],
    }
}

/// A joint that follows one of Mario's by another name, and the share it takes of that joint's own turn.
pub struct Link {
    pub joint: &'static str,
    pub marios: &'static str,
    pub share: f32,
}

fn link(joint: &'static str, marios: &'static str, share: f32) -> Link {
    Link { joint, marios, share }
}

/// `marios_joints`: the model has every joint of Mario's.
pub fn links(character: Character, marios_joints: bool) -> Vec<Link> {
    if marios_joints {
        // Legs under a dress swing less than Mario's, or they come through it.
        return match wears_a_dress(character) {
            true => vec![link("LegL1", "LegL1", 0.4), link("LegR1", "LegR1", 0.4), link("LegL2", "LegL2", 0.5), link("LegR2", "LegR2", 0.5)],
            false => Vec::new(),
        };
    }
    match character {
        // His feet hang from his body, and his whole short arm from his shoulder.
        Character::Toad => vec![
            link("body", "Spine1", 1.0),
            link("head", "Head", 1.0),
            link("FootL", "LegL1", 1.0),
            link("FootR", "LegR1", 1.0),
            link("ShoulderL", "ArmL1", 1.0),
            link("ArmL", "ArmL2", 1.0),
            link("ShoulderR", "ArmR1", 1.0),
            link("ArmR", "ArmR2", 1.0),
        ],
        Character::Chimp => vec![link("Spine", "Spine1", 1.0), link("AllRoot", "All_Root", 1.0)],
        Character::Waluigi => vec![
            link("LegL", "LegL1", 1.0),
            link("KneeL", "LegL2", 1.0),
            link("LegR", "LegR1", 1.0),
            link("KneeR", "LegR2", 1.0),
            link("ArmL", "ArmL1", 1.0),
            link("ElbowL", "ArmL2", 1.0),
            link("ArmR", "ArmR1", 1.0),
            link("ElbowR", "ArmR2", 1.0),
        ],
        Character::Peach => {
            vec![link("LegL1", "LegL1", 0.25), link("LegR1", "LegR1", 0.25), link("LegL2", "LegL2", 0.35), link("LegR2", "LegR2", 0.35)]
        }
        Character::Daisy => vec![
            link("LegL", "LegL1", 0.25),
            link("KneeL", "LegL2", 0.35),
            link("LegR", "LegR1", 0.25),
            link("KneeR", "LegR2", 0.35),
            link("ArmL", "ArmL1", 1.0),
            link("ElbowL", "ArmL2", 1.0),
            link("ArmR", "ArmR1", 1.0),
            link("ElbowR", "ArmR2", 1.0),
        ],
        Character::Rosalina => vec![
            link("LegL1", "LegL1", 0.25),
            link("LegR1", "LegR1", 0.25),
            link("LegL2", "LegL2", 0.35),
            link("LegR2", "LegR2", 0.35),
            link("SkirtL1", "LegL1", 0.2),
            link("SkirtR1", "LegR1", 0.2),
            link("SkirtL2", "LegL2", 0.2),
            link("SkirtR2", "LegR2", 0.2),
        ],
        _ => Vec::new(),
    }
}

/// How far the arms are turned out from the sides as they hang, in radians; Mario's hang wide of his belly.
pub fn arms_out(character: Character) -> f32 {
    let degrees: f32 = match character {
        Character::Toad => 40.0,
        Character::Waluigi => -24.0,
        Character::Wario => 8.0,
        _ if wears_a_dress(character) => -5.0,
        _ => 0.0,
    };
    degrees.to_radians()
}

pub fn wears_a_dress(character: Character) -> bool {
    matches!(character, Character::Peach | Character::Rosalina | Character::Daisy | Character::PrincessLuigi)
}
