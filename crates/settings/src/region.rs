//! The versions of the game, by the region they were sold in. Their discs differ in their game ID,
//! their languages and where things are in their program; the levels, the art and the save are the
//! same.

use crate::Language;

/// A version of the game that FaceShip can be built from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Region {
    #[default]
    NorthAmerica,
    Europe,
    Japan,
    /// Taiwan and Hong Kong: in traditional Chinese.
    Asia,
}

/// A language as a disc has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscLanguage {
    /// Its folder in the disc's `LocalizeData`.
    pub folder: &'static str,
    /// The console's number for it: what its language setting (`IPL.LNG`) holds.
    pub console_code: u8,
    /// Its name, in itself.
    pub label: &'static str,
}

const fn language(folder: &'static str, console_code: u8, label: &'static str) -> DiscLanguage {
    DiscLanguage { folder, console_code, label }
}

impl Region {
    pub const ALL: [Self; 4] = [Self::NorthAmerica, Self::Europe, Self::Japan, Self::Asia];

    /// The disc's game ID.
    pub const fn game_id(self) -> &'static str {
        match self {
            Self::NorthAmerica => "SB4E01",
            Self::Europe => "SB4P01",
            Self::Japan => "SB4J01",
            Self::Asia => "SB4W01",
        }
    }

    /// The version with this game ID, if FaceShip can be built from it.
    pub fn from_game_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|region| region.game_id() == id)
    }

    /// Where it was sold.
    pub const fn name(self) -> &'static str {
        match self {
            Self::NorthAmerica => "North America",
            Self::Europe => "Europe",
            Self::Japan => "Japan",
            Self::Asia => "Asia",
        }
    }

    /// The game's folder under `title/00010000` in the console's memory: its title's four letters,
    /// in hex.
    pub const fn title_folder(self) -> &'static str {
        match self {
            Self::NorthAmerica => "53423445",
            Self::Europe => "53423450",
            Self::Japan => "5342344a",
            Self::Asia => "53423457",
        }
    }

    /// Where the backups of this version's save are kept, in the `saves` folder beside the settings
    /// file: North America's directly in it (where they always were), each other version's in a
    /// folder of its own named by its game ID, so that one version's backups are never offered for
    /// another's. The launcher and the game both put them here.
    pub fn backups_in(self, saves: &std::path::Path) -> std::path::PathBuf {
        match self {
            Self::NorthAmerica => saves.to_path_buf(),
            other => saves.join(other.game_id()),
        }
    }

    /// The languages of the settings that this version has; none where it has one language that is
    /// not among them.
    pub const fn languages(self) -> &'static [Language] {
        match self {
            Self::NorthAmerica => &[Language::English, Language::French, Language::Spanish],
            Self::Europe => &[Language::English, Language::French, Language::German, Language::Italian, Language::Spanish],
            Self::Japan | Self::Asia => &[],
        }
    }

    /// The language the game is played in when `chosen` is: that one where this version has it,
    /// else the one it starts in. (Automatic: the system's, so.)
    pub fn language(self, chosen: Language) -> DiscLanguage {
        match (self, chosen.resolved()) {
            (Self::NorthAmerica, Language::French) => language("UsFrench", 3, "Français"),
            (Self::NorthAmerica, Language::Spanish) => language("UsSpanish", 4, "Español"),
            (Self::NorthAmerica, _) => language("UsEnglish", 1, "English"),
            (Self::Europe, Language::English | Language::Automatic) => language("EuEnglish", 1, "English"),
            (Self::Europe, Language::German) => language("EuGerman", 2, "Deutsch"),
            (Self::Europe, Language::French) => language("EuFrench", 3, "Français"),
            (Self::Europe, Language::Spanish) => language("EuSpanish", 4, "Español"),
            (Self::Europe, Language::Italian) => language("EuItalian", 5, "Italiano"),
            (Self::Japan, _) => language("JpJapanese", 0, "日本語"),
            // (Not the console's number for Chinese: the discs are for Japan's consoles, whose language
            // the game takes for its own. It finds no text with another.)
            (Self::Asia, _) => language("AsTradChinese", 0, "繁體中文"),
        }
    }
}

/// Why a disc that is this game cannot be used: a version that FaceShip does not know. `None` for
/// another game altogether.
pub fn unknown_version(game_id: &str) -> Option<&'static str> {
    (game_id.starts_with("SB4") && Region::from_game_id(game_id).is_none()).then_some(if game_id.starts_with("SB4K") { "Korea" } else { "another region" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_version_is_found_by_its_id_and_has_its_own_folder() {
        for region in Region::ALL {
            assert_eq!(Region::from_game_id(region.game_id()), Some(region));
            let letters: String = region.game_id()[..4].bytes().map(|b| format!("{b:02x}")).collect();
            assert_eq!(region.title_folder(), letters);
        }
        assert_eq!(Region::from_game_id("SB4K01"), None);
        assert_eq!((unknown_version("SB4K01"), unknown_version("SB4E01"), unknown_version("RMGE01")), (Some("Korea"), None, None));
    }

    #[test]
    fn each_versions_backups_are_apart_and_north_americas_are_where_they_were() {
        let saves = std::path::Path::new("saves");
        assert_eq!(Region::NorthAmerica.backups_in(saves), saves);
        let folders: Vec<_> = Region::ALL.iter().map(|r| r.backups_in(saves)).collect();
        assert_eq!(folders.iter().collect::<std::collections::HashSet<_>>().len(), 4);
        assert_eq!(Region::Asia.backups_in(saves), saves.join("SB4W01"));
    }

    #[test]
    fn a_language_a_version_lacks_is_the_one_it_starts_in() {
        for region in Region::ALL {
            for chosen in Language::ALL {
                let language = region.language(chosen);
                assert_eq!(region.languages().contains(&chosen), language.label == chosen.label(), "{region:?} {chosen:?}");
            }
        }
        assert_eq!(Region::NorthAmerica.language(Language::German).folder, "UsEnglish");
        assert_eq!(Region::Europe.language(Language::German).console_code, 2);
        assert_eq!(Region::Japan.language(Language::French).folder, "JpJapanese");
    }
}
