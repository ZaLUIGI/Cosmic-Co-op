//! What is seen of the session from outside: the room server's list of public games, and the player's Discord.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_coop::{Browser, Info, Listing, PublicRooms, RoomStatus};
use sb4_render::coop_page::{PublicGame, PublicGames};

use super::{COOP, Coop};

static PUBLIC: AtomicBool = AtomicBool::new(false);
static BROWSER: LazyLock<Browser> = LazyLock::new(Browser::default);

/// Puts the game this player hosts, now or next, on the public list, or takes it off.
pub fn set_public(public: bool) {
    PUBLIC.store(public, Ordering::Relaxed);
}

impl Coop {
    pub(super) fn listing(&self, mine: &Info) -> Listing {
        Listing {
            public: PUBLIC.load(Ordering::Relaxed),
            players: (self.names.len() + 1).try_into().unwrap_or(u8::MAX),
            scenario: mine.scenario.clamp(0, 255) as u8,
            name: self.name.clone(),
            stage: mine.stage.clone(),
            mods: mine.mods.clone(),
        }
    }
}

/// The public games, for the Join page.
pub fn public_games() -> PublicGames {
    match BROWSER.rooms(sb4_coop::ROOM_SERVERS) {
        PublicRooms::Looking => PublicGames::Looking,
        PublicRooms::Unreachable => PublicGames::Unreachable,
        PublicRooms::Listed(rooms) => PublicGames::Listed(rooms.into_iter().map(game).collect()),
    }
}

fn game(room: sb4_coop::PublicRoom) -> PublicGame {
    PublicGame {
        place: crate::presence::place(&room.stage, room.scenario.into()),
        mods: room.mods.split('|').filter(|name| !name.is_empty()).map(str::to_string).collect(),
        code: room.code,
        name: room.name,
        players: room.players,
        most: room.most,
        full: room.full,
        same_version: room.same_version,
    }
}

/// The session as Discord shows it.
pub struct Here {
    pub hosting: bool,
    pub players: u32,
    /// How many may play, which only the host knows.
    pub most: Option<u32>,
    pub code: Option<String>,
    pub public: bool,
}

/// The session this player is in.
pub fn here() -> Option<Here> {
    let guard = COOP.lock().unwrap();
    let coop = guard.as_ref().filter(|coop| coop.ended.is_none() && coop.session.my_id().is_some())?;
    let code = match coop.session.room() {
        RoomStatus { code: Some(code), .. } if coop.hosting => Some(code),
        _ => coop.joined_by.clone(),
    };
    Some(Here {
        hosting: coop.hosting,
        players: coop.names.len() as u32 + 1,
        most: coop.hosting.then_some(coop.most as u32),
        code,
        public: coop.hosting && PUBLIC.load(Ordering::Relaxed),
    })
}
