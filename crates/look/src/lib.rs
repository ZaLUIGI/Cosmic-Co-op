//! The launcher's look, shared with the game: the game's own fonts, window frames, buttons and
//! pictures read from the player's files ([`assets`], [`gamefiles`]), drawn with egui as the
//! launcher's controls ([`ui`]), the pieces of its settings pages ([`page`]) and its settings
//! screen itself ([`settings`]), which the game's own settings menu is too, so both show the
//! same thing in the same way. Its own words are in the game's language ([`words`]).
#![deny(unsafe_op_in_unsafe_fn)]

pub use sb4_formats as formats;

pub mod assets;
pub mod gamefiles;
pub mod hdr;
pub mod jukebox;
pub mod messages;
pub mod monitors;
pub mod page;
mod play_page;
pub mod prompts;
pub mod settings;
pub mod status;
pub mod ui;
pub mod util;
pub mod words;

/// Reads the system's language for the settings' Automatic, where the settings cannot read it
/// themselves (see [`sb4_settings::set_system_tag`]): on Windows, the user's display language. The
/// launcher and the game call it first, before any language is resolved.
pub fn read_system_language() {
    #[cfg(windows)]
    sb4_settings::set_system_tag(windows_display_language());
}

/// The user's display language as a tag (`es-ES`); empty where Windows says none.
#[cfg(windows)]
fn windows_display_language() -> String {
    use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
    const LOCALE_NAME_MAX_LENGTH: usize = 85;
    let mut name = [0u16; LOCALE_NAME_MAX_LENGTH];
    // SAFETY: GetUserDefaultUILanguage takes nothing; LCIDToLocaleName writes at most the length
    // given into the buffer, which is that long, and says how many it wrote, its 0 included.
    let n = unsafe { LCIDToLocaleName(u32::from(GetUserDefaultUILanguage()), name.as_mut_ptr(), name.len() as i32, 0) };
    if n <= 1 { String::new() } else { String::from_utf16_lossy(&name[..n as usize - 1]) }
}
