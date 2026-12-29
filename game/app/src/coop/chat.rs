//! What the others and the session say to this player: chat lines, and the notices of players coming, going and running other mods.

use sb4_coop::Session;
use sb4_render::coop_panel;
use sb4_settings::Character;

pub fn joined(id: u8, name: &str) {
    coop_panel::notice(&format!("{name} joined (player {id})"));
}

pub fn left(name: &str) {
    coop_panel::notice(&format!("{name} left"));
}

/// The session is over, and why.
pub fn ended(why: &str) {
    coop_panel::notice(why);
}

/// Says so when `name` runs other mods than this player does.
pub fn mods_differ(name: &str, theirs: &str, mine: &str) {
    let (theirs, mine) = (mod_names(theirs), mod_names(mine));
    let (they_only, you_only) = (only(&theirs, &mine), only(&mine, &theirs));
    if they_only.is_empty() && you_only.is_empty() {
        return;
    }
    let mut note = format!("{name} has other mods than you (");
    if !they_only.is_empty() {
        note += &format!("they have {they_only}");
        if !you_only.is_empty() {
            note += "; ";
        }
    }
    if !you_only.is_empty() {
        note += &format!("you have {you_only}");
    }
    coop_panel::notice(&(note + "): things may look different between you"));
}

fn mod_names(list: &str) -> Vec<&str> {
    list.split('|').filter(|name| !name.is_empty()).collect()
}

/// The names in `these` that `those` lack.
fn only(these: &[&str], those: &[&str]) -> String {
    these.iter().filter(|name| !those.contains(name)).copied().collect::<Vec<_>>().join(", ")
}

/// A line in the chat, in the colour of the character who said it.
pub fn line(name: &str, character: Character, text: &str) {
    coop_panel::chat_line(name, character.colour(), text);
}

/// Sends what this player typed in the chat, and shows it to them too.
pub fn send_typed(session: &Session, name: &str) {
    while let Some(text) = coop_panel::take_typed() {
        let text = text.trim();
        if !text.is_empty() {
            session.send_chat(text);
            line(name, crate::character::shown(), text);
        }
    }
}
