//! What names this build of the game: its title, its folder under the user's settings and the names
//! other programs see. It runs beside Cosmic Co-op 0.9 and beside FaceShip itself, so no folder or
//! system name may be one of theirs; keeping them here lets the product be renamed in one change.

/// The name players see: window title and menus.
pub const NAME: &str = "Cosmic Co-op";

/// The version players see on the title.
pub const VERSION: &str = "v0.9.8";

/// Folder name under the per-user configuration directory (settings, saves, dumps, caches).
pub const DIR_NAME: &str = "CosmicCoopR";

/// What a Linux desktop knows the game's and the launcher's windows by.
pub const GAME_APP_ID: &str = "cosmic-coop-r";
pub const LAUNCHER_APP_ID: &str = "cosmic-coop-r-launcher";

/// The folder in an install that holds everything but what the player starts.
pub const FILES_DIR: &str = "cosmic-files";

/// The app on macOS, and what the system keeps its permissions under.
pub const MAC_APP: &str = "CosmicCoop.app";
pub const MAC_IDENTIFIER: &str = "io.github.zaluigi.cosmic-co-op-r";

/// The named event the launcher's Recenter button sets for the game running in VR.
pub const VR_RECENTER_EVENT: &str = "Local\\CosmicCoopR-vr-recenter";

/// First bytes of every co-op connection: anything else (Cosmic Co-op 0.9's players included)
/// is turned away.
pub const NET_MAGIC: [u8; 4] = *b"CCR\x01";

/// The port a co-op host listens on, unless told otherwise. Not one of Cosmic Co-op's.
pub const NET_PORT: u16 = 27051;

/// The co-op messages' version: players must have the same one to play together.
pub const NET_PROTOCOL: u32 = 20;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_not_cosmic_coops_or_faceships() {
        for taken in ["Galaxy2Coop", "sb4-recomp", "sb4-game", "sb4-launcher", "FaceShip.app"] {
            assert!(![DIR_NAME, GAME_APP_ID, LAUNCHER_APP_ID, MAC_APP].contains(&taken));
            assert!(!VR_RECENTER_EVENT.contains(taken));
        }
        assert!(VR_RECENTER_EVENT.contains(DIR_NAME));
    }
}
