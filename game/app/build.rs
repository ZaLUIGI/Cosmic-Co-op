//! Gives the game's program file the game's own icon, the one its save file shows (Mario and a
//! Luma): Explorer and the taskbar show it, and the game's window takes it from the program
//! (resource 1).
//!
//! The icon is made from the player's game files, so it is not in the repository:
//! `sb4-launcher --write-game-icon <game folder> game/app/icon.ico` writes it, and the next build
//! of the game puts it in. Without it the game has no icon of its own.

#[path = "../commit.rs"]
mod commit;
#[path = "../../launcher/icon_resource.rs"]
mod icon_resource;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../commit.rs");
    println!("cargo:rerun-if-changed=../../launcher/icon_resource.rs");
    icon_resource::embed(std::path::Path::new("icon.ico"));
    commit::tell();
}
