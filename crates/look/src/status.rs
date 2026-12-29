//! The words of the Discord status: where the player is, in the game's own words in the language it is played in (the galaxy's
//! name and the mission's, as the game's message files have them) and what they have (stars and lives).

use crate::assets::open_archive;
use crate::formats::{bcsv::Table, msbt};
use crate::gamefiles::GameDir;
pub use sb4_presence::text::counts as counts_line;
use sb4_presence::text::Lang;
use sb4_settings::DiscLanguage;
use std::collections::HashMap;

const MESSAGES: &str = "MessageData/SystemMessage.arc";
/// The message that says where the ship's button on the map goes, which ends in the ship's name.
const SHIP_MESSAGES: &str = "MessageData/LayoutMessage.arc";
const SHIP_LABEL: &str = "GalaxySelect_StartMarioFace";

/// Where in the game the player is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place<'a> {
    /// The title screen and the file select.
    Menu,
    /// The hub, Starship Mario.
    Ship,
    /// A world's map: the stage's name (`WorldMap03Galaxy`).
    Map(&'a str),
    /// A level and its mission (from 1).
    Level { stage: &'a str, mission: u32 },
}

/// The names of the galaxies and of their missions.
#[derive(Default)]
pub struct StageNames {
    galaxies: HashMap<String, String>,
    missions: HashMap<String, String>,
    /// The scenarios that are Green Stars, by stage and scenario (`StarCreekGalaxy4`): which Green Star of its galaxy each is.
    /// The game names these `GreenStar1` to `GreenStar3`, not after the galaxy.
    greens: HashMap<String, u32>,
    /// What stands for the title screen and the file select, in the language.
    menus: &'static str,
    /// What the game's own text of the language calls the hub, Starship Mario in America's English.
    ship: String,
}

impl StageNames {
    /// Reads them from the game's `files` folder, in the language's own folder.
    pub fn read(game: &GameDir, language: DiscLanguage) -> StageNames {
        let lang = Lang::of_folder(language.folder);
        let mut names = StageNames { menus: lang.in_the_menus(), ship: lang.ship().to_string(), ..Default::default() };
        names.read_ship(game, language, lang);
        let Some(archive) = open_archive(game, &format!("LocalizeData/{}/{MESSAGES}", language.folder)) else { return names };
        for (file, prefix, into) in [("GalaxyName.msbt", "GalaxyName_", 0), ("ScenarioName.msbt", "ScenarioName_", 1)] {
            let Some(messages) = archive.find_suffix(file).and_then(|f| msbt::decode_units(archive.bytes(f))) else { continue };
            for (label, units) in messages {
                // A name may be on two lines in the game; the status has it on one, with one space.
                let text = plain(&units, lang.player()).split_whitespace().collect::<Vec<_>>().join(" ");
                let Some(key) = label.strip_prefix(prefix) else { continue };
                if !text.is_empty() {
                    let table = if into == 0 { &mut names.galaxies } else { &mut names.missions };
                    table.insert(key.to_string(), text);
                }
            }
        }
        let stages: Vec<String> = names.galaxies.keys().filter(|k| !k.starts_with("WorldMap")).cloned().collect();
        for stage in stages {
            let Some(scenarios) = open_archive(game, &format!("StageData/{stage}/{stage}Scenario.arc")) else { continue };
            let Some(data) = scenarios.find_suffix("ScenarioData.bcsv").and_then(|f| Table::decode(scenarios.bytes(f))) else { continue };
            let mut green: Vec<i64> = (0..data.len())
                .filter(|&row| data.text(row, "PowerStarType") == Some("Green"))
                .filter_map(|row| data.int(row, "ScenarioNo"))
                .collect();
            green.sort_unstable();
            for (index, scenario) in green.into_iter().enumerate() {
                names.greens.insert(format!("{stage}{scenario}"), index as u32 + 1);
            }
        }
        names
    }

    /// The hub's name in the game's own words, from the sentence that ends in it, where the
    /// language's files have one; else the language's table has it.
    fn read_ship(&mut self, game: &GameDir, language: DiscLanguage, lang: Lang) {
        let Some(archive) = open_archive(game, &format!("LocalizeData/{}/{SHIP_MESSAGES}", language.folder)) else { return };
        let Some(messages) = archive.find_suffix("Layout_GalaxySelect.msbt").and_then(|f| msbt::decode(archive.bytes(f))) else { return };
        let sentence = messages.into_iter().find(|(label, _)| label == SHIP_LABEL).and_then(|(_, text)| lang.ship_in(&text));
        if let Some(name) = sentence {
            self.ship = name;
        }
    }

    /// The hub's name.
    pub fn ship(&self) -> &str {
        if self.ship.is_empty() { Lang::English.ship() } else { &self.ship }
    }

    pub fn from_pairs(galaxies: &[(&str, &str)], missions: &[(&str, &str)]) -> StageNames {
        let table = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        StageNames { galaxies: table(galaxies), missions: table(missions), menus: "In the menus", ship: Lang::English.ship().to_string(), ..Default::default() }
    }

    /// Marks a scenario as the `n`th Green Star of its galaxy (for tests).
    pub fn with_green(mut self, stage: &str, scenario: u32, n: u32) -> StageNames {
        self.greens.insert(format!("{stage}{scenario}"), n);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.galaxies.is_empty()
    }

    /// The first line of the status.
    pub fn details(&self, place: Place) -> String {
        match place {
            Place::Menu => self.menus.to_string(),
            Place::Ship => self.ship().to_string(),
            Place::Map(stage) => match self.galaxies.get(stage) {
                Some(world) => format!("{}: {world}", self.ship()),
                None => self.ship().to_string(),
            },
            Place::Level { stage, mission } => {
                let galaxy = self.galaxies.get(stage).map(String::as_str).unwrap_or("Super Mario Galaxy 2");
                let key = match self.greens.get(&format!("{stage}{mission}")) {
                    Some(n) => format!("GreenStar{n}"),
                    None => format!("{stage}{mission}"),
                };
                match self.missions.get(&key) {
                    Some(mission) => format!("{galaxy} - {mission}"),
                    None => galaxy.to_string(),
                }
            }
        }
    }
}

/// The control code's first unit, the unit that ends a region of one, and the group of the player's name.
const CODE: u16 = 0x0E;
const REGION_END: u16 = 0x0F;
const NAME_GROUP: u16 = 5;

/// A message's text without its control codes, where the game puts the player's name in: `player`
/// (Mario's: the status does not know whose it is). A code is its first unit, its group, its type, the bytes of its parameters, then the parameters.
fn plain(units: &[u16], player: &str) -> String {
    let mut text: Vec<u16> = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        match units[at] {
            CODE => {
                if units.get(at + 1) == Some(&NAME_GROUP) {
                    text.extend(player.encode_utf16());
                }
                at += 4 + units.get(at + 3).map_or(0, |bytes| *bytes as usize / 2);
            }
            REGION_END => at += 3,
            unit => {
                text.push(unit);
                at += 1;
            }
        }
    }
    String::from_utf16_lossy(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_line_is_the_galaxy_and_the_mission_in_the_games_words() {
        let names = StageNames::from_pairs(
            &[("StarCreekGalaxy", "Cosmic Cove Galaxy"), ("WorldMap02Galaxy", "World 2")],
            &[("StarCreekGalaxy2", "Dive into the Cosmic Cove")],
        );
        assert_eq!(names.details(Place::Level { stage: "StarCreekGalaxy", mission: 2 }), "Cosmic Cove Galaxy - Dive into the Cosmic Cove");
        assert_eq!(names.details(Place::Level { stage: "StarCreekGalaxy", mission: 9 }), "Cosmic Cove Galaxy");
        // While the scenario select is open the game holds -1 as the scenario: the galaxy alone is said.
        assert_eq!(names.details(Place::Level { stage: "StarCreekGalaxy", mission: u32::MAX }), "Cosmic Cove Galaxy");
        assert_eq!(names.details(Place::Level { stage: "StarCreekGalaxy", mission: 0 }), "Cosmic Cove Galaxy");
        assert_eq!(names.details(Place::Level { stage: "Unknown", mission: 1 }), "Super Mario Galaxy 2");
        assert_eq!(names.details(Place::Map("WorldMap02Galaxy")), "Starship Mario: World 2");
        assert_eq!(names.details(Place::Map("WorldMap05Galaxy")), "Starship Mario");
        assert_eq!(names.details(Place::Ship), "Starship Mario");
        assert_eq!(names.details(Place::Menu), "In the menus");
    }

    #[test]
    fn the_hub_is_named_as_each_language_of_each_version_names_it() {
        use sb4_settings::Region;
        let mut seen = 0;
        for folder in crate::gamefiles::test_games() {
            let Some(game) = GameDir::locate(&folder) else { continue };
            let Some(region) = game.game_id().as_deref().and_then(Region::from_game_id) else { continue };
            // The languages the version has: Japan's and Asia's have one, which any choice gets.
            let chosen = if region.languages().is_empty() { vec![sb4_settings::Language::English] } else { region.languages().to_vec() };
            for language in chosen {
                let disc = region.language(language);
                let names = StageNames::read(&game, disc);
                let lang = Lang::of_folder(disc.folder);
                // Read from the game's sentence, it is what the table says; the lines are named by it.
                assert_eq!(names.ship(), lang.ship(), "{}", disc.folder);
                assert_eq!(names.details(Place::Ship), lang.ship());
                assert!(names.details(Place::Map("NoSuchWorld")).starts_with(lang.ship()));
                // The galaxies are there, with no furigana or code in their names.
                assert!(!names.is_empty(), "{}", disc.folder);
                for place in [Place::Level { stage: "BigGalaxy", mission: 1 }, Place::Level { stage: "GhostConveyorGalaxy", mission: 1 }] {
                    let line = names.details(place);
                    assert!(!line.chars().any(|c| c.is_control() || c == '\u{FFFD}'), "{}: {line}", disc.folder);
                    assert!(!line.contains("  "), "{}: {line}", disc.folder);
                    assert_ne!(line, "Super Mario Galaxy 2", "{} has the galaxy's name", disc.folder);
                    eprintln!("{}: {line} | {}", disc.folder, counts_line(lang, 242, 4));
                }
                seen += 1;
            }
        }
        eprintln!("{seen} languages of the game's files read");
    }

    #[test]
    fn a_green_star_scenario_is_named_by_its_number_among_the_galaxys_green_stars() {
        let names = StageNames::from_pairs(&[("StarCreekGalaxy", "Cosmic Cove Galaxy")], &[("GreenStar2", "Green Star 2")]).with_green("StarCreekGalaxy", 5, 2);
        assert_eq!(names.details(Place::Level { stage: "StarCreekGalaxy", mission: 5 }), "Cosmic Cove Galaxy - Green Star 2");
        assert_eq!(names.details(Place::Level { stage: "StarCreekGalaxy", mission: 6 }), "Cosmic Cove Galaxy");
    }

    #[test]
    fn the_players_name_is_put_in_and_other_codes_are_dropped() {
        let name = [0x0E, 5, 0, 2, 0xCD];
        let colour = [0x0E, 0, 3, 2, 0xFFFF];
        let units: Vec<u16> = [&[0xA1][..], &name, &[0x20], &colour, &[0x76, 0x73, 0x0F, 0, 0, 0x21]].concat();
        assert_eq!(plain(&units, "Mario"), "\u{a1}Mario vs!");
    }

    #[test]
    fn the_second_line_follows_the_language() {
        assert_eq!(counts_line(Lang::French, 242, 4), "242 étoiles, 4 vies");
        assert_eq!(counts_line(Lang::Spanish, 1, 1), "1 estrella, 1 vida");
    }

    /// Development aid: `SB4_GAME_FILES=<files folder or its parent> SB4_STATUS_OUT=<file> cargo test -p sb4-look status -- --ignored`
    /// writes the first line the status would show for every stage and scenario on the disc, in each language, and fails if one
    /// is over what Discord takes.
    #[test]
    #[ignore]
    fn every_stage_of_the_disc_has_a_line_that_fits() {
        let (Ok(dir), Ok(out)) = (std::env::var("SB4_GAME_FILES"), std::env::var("SB4_STATUS_OUT")) else { return };
        let game = GameDir::locate(std::path::Path::new(&dir)).unwrap();
        let mut report = String::new();
        let mut stages: Vec<String> = std::fs::read_dir(game.files.join("StageData")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        stages.sort();
        let region = game.game_id().as_deref().and_then(sb4_settings::Region::from_game_id).unwrap();
        let chosen = if region.languages().is_empty() { vec![sb4_settings::Language::English] } else { region.languages().to_vec() };
        for language in chosen {
            let language = region.language(language);
            let names = StageNames::read(&game, language);
            for stage in stages.iter().filter(|s| s.ends_with("Galaxy")) {
                let count = open_archive(&game, &format!("StageData/{stage}/{stage}Scenario.arc"))
                    .and_then(|a| a.find_suffix("ScenarioData.bcsv").and_then(|f| Table::decode(a.bytes(f))))
                    .map_or(1, |t| t.len() as u32);
                for mission in 1..=count {
                    let place = if stage.starts_with("WorldMap") { Place::Map(stage) } else { Place::Level { stage, mission } };
                    let line = names.details(place);
                    assert!(sb4_presence::fit(&line).is_some(), "{stage}:{mission}: {line}");
                    report += &format!("{}\t{stage}:{mission}\t{line}\n", language.folder);
                }
            }
        }
        std::fs::write(out, report).unwrap();
    }
}
