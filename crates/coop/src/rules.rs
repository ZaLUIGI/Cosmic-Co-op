//! What the host decides for the whole session.

use sb4_settings::{CoopSettings, CoopStars, CoopTouching};

/// The host's choices, told to every player who joins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    /// A star one player gets counts for everyone.
    pub shared_stars: bool,
    /// What two players touching do: 0 nothing, 1 bounce, 2 push.
    pub touching: u8,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { shared_stars: true, touching: 1 }
    }
}

impl Rules {
    /// The most the touching setting goes to.
    pub const MOST_TOUCHING: u8 = 2;
}

impl From<&CoopSettings> for Rules {
    fn from(settings: &CoopSettings) -> Self {
        Rules {
            shared_stars: settings.stars == CoopStars::Shared,
            touching: match settings.touching {
                CoopTouching::Off => 0,
                CoopTouching::Bounce => 1,
                CoopTouching::Push => 2,
            },
        }
    }
}
