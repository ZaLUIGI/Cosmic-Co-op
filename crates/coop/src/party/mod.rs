//! Hide and Seek: the rules of a round, free of the game. The host runs a [`Party`] and tells everyone its [`State`]; guests only
//! ask (loaded, caught, out) and show what the host says.

mod message;
mod pick;
mod returns;
mod round;

pub use message::{Event, MARK, Message, Request, State, is_party};
pub use pick::Dice;
pub use returns::{CATCH_REACH, CATCH_SLACK, Claims, Refusal, ReturnLimits, SEEKER_REACH, within_catch};
pub use round::Party;

/// The maps a round can be played on: galaxy and the name shown. Every one is played in its first scenario.
pub const MAPS: [(&str, &str); 15] = [
    ("TropicalResortGalaxy", "Starshine Beach"),
    ("YosshiHomeGalaxy", "Yoshi Star"),
    ("IslandFleetGalaxy", "Sky Station"),
    ("MokumokuValleyGalaxy", "Fluffy Bluff"),
    ("HomeCenterGalaxy", "Puzzle Plank"),
    ("GoroRockGalaxy", "Boulder Bowl"),
    ("StarCreekGalaxy", "Cosmic Cove"),
    ("BigTree2Galaxy", "Tall Trunk"),
    ("CloudGardenGalaxy", "Cloudy Court"),
    ("WhiteSnowGalaxy", "Freezy Flake"),
    ("BigGalaxy", "Supermassive"),
    ("WanwanFactoryGalaxy", "Chompworks"),
    ("HoneyBeeVillageGalaxy", "Honeyhop"),
    ("KachikochiLavaGalaxy", "Shiverburn"),
    ("LongForCastleGalaxy", "Throwback"),
];
/// Every party map is played in its first scenario.
pub const SCENARIO: u8 = 1;

pub use sb4_settings::{PARTY_HIDE_DEFAULT as DEFAULT_HIDE_SECS, PARTY_HIDE_SECS as HIDE_SECS, PARTY_HIDE_STEP as HIDE_STEP};
pub use sb4_settings::{PARTY_SEEK_DEFAULT as DEFAULT_SEEK_SECS, PARTY_SEEK_SECS as SEEK_SECS, PARTY_SEEK_STEP as SEEK_STEP};

/// `Settings::seeker` when the host leaves the choice to the rule.
pub const NO_SEEKER: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Off,
    Lobby,
    Loading,
    Hide,
    Seek,
    End,
}

impl Phase {
    pub fn from_byte(b: u8) -> Option<Phase> {
        [Phase::Off, Phase::Lobby, Phase::Loading, Phase::Hide, Phase::Seek, Phase::End].get(usize::from(b)).copied()
    }

    /// A round is on, from the loading to the result.
    pub fn in_round(self) -> bool {
        matches!(self, Phase::Loading | Phase::Hide | Phase::Seek | Phase::End)
    }

    /// Hiders hide or seekers seek.
    pub fn playing(self) -> bool {
        matches!(self, Phase::Hide | Phase::Seek)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    None,
    Hider,
    Seeker,
}

impl Role {
    pub fn from_byte(b: u8) -> Option<Role> {
        [Role::None, Role::Hider, Role::Seeker].get(usize::from(b)).copied()
    }
}

/// Who seeks when the host names nobody.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Next {
    #[default]
    Random,
    FirstCaught,
    LastFound,
}

impl Next {
    pub const ALL: [Next; 3] = [Next::Random, Next::FirstCaught, Next::LastFound];

    pub fn from_byte(b: u8) -> Option<Next> {
        Next::ALL.get(usize::from(b)).copied()
    }

    pub fn label(self) -> &'static str {
        sb4_settings::CoopNext::ALL[self as usize].label()
    }

    pub fn tip(self) -> &'static str {
        sb4_settings::CoopNext::ALL[self as usize].tip()
    }
}

/// What the host chooses for the rounds to come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// 0 for a random map, else the map's number counted from 1.
    pub map: u8,
    pub hide_secs: u16,
    pub seek_secs: u16,
    pub next: Next,
    /// The player who seeks next, or [`NO_SEEKER`].
    pub seeker: u8,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { map: 0, hide_secs: DEFAULT_HIDE_SECS, seek_secs: DEFAULT_SEEK_SECS, next: Next::Random, seeker: NO_SEEKER }
    }
}

impl From<&sb4_settings::CoopSettings> for Settings {
    /// What the Host page chose; the map and the seeker are picked in the player list.
    fn from(page: &sb4_settings::CoopSettings) -> Settings {
        let next = match page.party_next {
            sb4_settings::CoopNext::Random => Next::Random,
            sb4_settings::CoopNext::FirstCaught => Next::FirstCaught,
            sb4_settings::CoopNext::LastFound => Next::LastFound,
        };
        Settings { hide_secs: page.party_hide_secs, seek_secs: page.party_seek_secs, next, ..Settings::default() }.clamped()
    }
}

impl Settings {
    /// The same with every choice put inside what it can be.
    pub fn clamped(self) -> Settings {
        Settings {
            map: self.map.min(MAPS.len() as u8),
            hide_secs: self.hide_secs.clamp(*HIDE_SECS.start(), *HIDE_SECS.end()),
            seek_secs: self.seek_secs.clamp(*SEEK_SECS.start(), *SEEK_SECS.end()),
            ..self
        }
    }
}

/// One player's part in the rounds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Member {
    pub id: u8,
    pub role: Role,
    pub score: u16,
    /// What the last round gave.
    pub gain: u8,
    pub catches: u8,
    /// Seconds into the Seek phase the player stayed free: 0 for a seeker all round, [`FREE_ALL_ROUND`] for a hider never caught.
    pub free_secs: u16,
}

pub const FREE_ALL_ROUND: u16 = 0xFFFF;

/// Points for a catch, for each 30 seconds a hider stays free, and for never being caught.
pub const CATCH_POINTS: u16 = 3;
pub const FREE_SECS_PER_POINT: u32 = 30;
pub const FREE_BONUS: u32 = 5;
