//! Online co-op networking: one player hosts, the others join, and everyone sees everyone's pose.
//!
//! The network runs on its own thread; the game talks to it through [`Session`], whose methods
//! never block. The transport is ENet, so every connection proves it speaks this program's
//! protocol (see `sb4_settings::product`) before it counts as a player.
//!
//! ```no_run
//! let host = sb4_coop::Session::host(0, "Mario", 16, sb4_coop::Rules::default(), None).unwrap();
//! let guest = sb4_coop::Session::join(([127, 0, 0, 1], host.local_port()).into(), "Luigi").unwrap();
//! for event in guest.poll() {
//!     println!("{event:?}");
//! }
//! ```

pub mod archives;
mod glide;
mod hosting;
mod joining;
mod joint;
mod net;
mod options;
mod pace;
pub mod party;
mod pings;
mod public;
mod room;
mod rules;
mod session;
mod state;
mod wire;

pub use glide::Glide;
pub use joint::Joint;
pub use options::HostOptions;
pub use public::{Browser, Listing, PublicRoom, PublicRooms};
pub use rules::Rules;
pub use wire::{CHAT_MAX, Info, SAVE_SIZE, WORLD_MAX};
pub use room::{RoomStatus, SERVERS as ROOM_SERVERS, is_code};
pub use session::{Event, Session};
pub use state::{MAX_JOINTS, MAX_PARTS, Part, PlayerState, Sound, SoundKind, WHOLE, action};

#[cfg(test)]
mod tests;
