//! Where this player is, and how the player list says where each one is.

use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};

use sb4_coop::{Info, Rules};
use sb4_render::coop_panel::Player;
use sb4_settings::{Character, Portrait, ToadColour, YoshiColour};

use crate::character;

/// The host is always player 0.
pub(super) const HOST: u8 = 0;

const GALAXY: &str = "Galaxy";
pub(super) const SHIP: &str = "MarioFaceShipGalaxy";
const FILE_SELECT: &str = "FileSelect";

/// The rules line of the player list.
pub fn rules_line(rules: Rules) -> String {
    let stars = if rules.shared_stars { "shared" } else { "race" };
    let bumping = match rules.touching {
        0 => "off",
        1 => "bounce",
        _ => "push",
    };
    format!("Co-op, stars {stars}, bumping {bumping}")
}

struct Seen {
    stage: String,
    scenario: u8,
    /// Whether Mario updated in this scene: he does not in a cutscene or the pause menu, which are still the stage.
    here: bool,
}

/// The Power Stars this player got since the session began, each by its stage and number.
static STARS: Mutex<BTreeSet<(String, u32)>> = Mutex::new(BTreeSet::new());

static SEEN: Mutex<Seen> = Mutex::new(Seen { stage: String::new(), scenario: 0, here: false });

/// Mario updated in this stage.
pub fn seen(stage: &str, scenario: u8) {
    let mut seen = SEEN.lock().unwrap();
    if seen.stage != stage {
        seen.stage = stage.to_string();
    }
    seen.scenario = scenario;
    seen.here = true;
}

/// The stage's scene is over: the player is between stages until Mario updates in the next.
pub fn scene_gone() {
    SEEN.lock().unwrap().here = false;
}

/// The stage and scenario this player is in: none on the title and the file select.
fn here() -> (String, i32) {
    let seen = SEEN.lock().unwrap();
    if !seen.here || seen.stage == FILE_SELECT {
        return (String::new(), 0);
    }
    (seen.stage.clone(), i32::from(seen.scenario))
}

/// What this player tells the others of themselves.
pub fn info() -> Info {
    let (stage, scenario) = here();
    Info {
        stage,
        scenario,
        character: character::shown().number(),
        toad_colour: character::toad_colour().number(),
        yoshi_colour: character::yoshi_colour().number(),
        mods: local_mods().into(),
        stars: STARS.lock().unwrap().len().try_into().unwrap_or(u16::MAX),
    }
}

/// This player got a star of the stage they are in.
pub fn add_star(id: u32) {
    let stage = SEEN.lock().unwrap().stage.clone();
    STARS.lock().unwrap().insert((stage, id));
}

/// A new session counts from nothing.
pub fn reset_stars() {
    STARS.lock().unwrap().clear();
}

/// The mods in use, as the others get them: names apart by `|`.
pub fn local_mods() -> &'static str {
    static NAMES: OnceLock<String> = OnceLock::new();
    NAMES.get_or_init(|| sb4_hw::mods::names().join("|"))
}

/// A stage to play in: the title and the file select have one of their own behind them.
pub fn in_stage(stage: &str) -> bool {
    !stage.is_empty() && stage != FILE_SELECT
}

/// A stage as the player list shows it: no "Galaxy" on the name, and its scenario after it.
pub fn stage_text(stage: &str, scenario: i32) -> String {
    if stage.is_empty() {
        return "in the menus".into();
    }
    if stage == SHIP {
        return "Starship".into();
    }
    let name = if stage.len() > GALAXY.len() { stage.strip_suffix(GALAXY).unwrap_or(stage) } else { stage };
    format!("{name} ({scenario})")
}

/// What a player looks like in the lists and on the tags.
pub fn face(info: &Info) -> Portrait {
    Portrait {
        character: Character::numbered(info.character),
        toad: ToadColour::numbered(info.toad_colour),
        yoshi: YoshiColour::numbered(info.yoshi_colour),
    }
}

/// A row of the player list.
pub fn player(id: u8, name: &str, info: &Info, you: bool, ping: Option<u16>) -> Player {
    Player {
        id,
        name: name.into(),
        face: face(info),
        place: stage_text(&info.stage, info.scenario),
        ping,
        you,
        host: id == HOST,
        can_warp: false,
        can_spectate: false,
        watched: false,
        standing: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_line_has_the_hosts_choices() {
        assert_eq!(rules_line(Rules::default()), "Co-op, stars shared, bumping bounce");
        assert_eq!(rules_line(Rules { shared_stars: false, touching: 2 }), "Co-op, stars race, bumping push");
        assert_eq!(rules_line(Rules { shared_stars: true, touching: 0 }), "Co-op, stars shared, bumping off");
    }

    #[test]
    fn a_stage_is_its_name_without_galaxy_and_its_scenario() {
        assert_eq!(stage_text("HoneyBeeKingdomGalaxy", 2), "HoneyBeeKingdom (2)");
        assert_eq!(stage_text("MarioFaceShipGalaxy", 1), "Starship");
        assert_eq!(stage_text("", 0), "in the menus");
        assert_eq!(stage_text("Galaxy", 1), "Galaxy (1)");
    }
}
