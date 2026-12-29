//! Gives the launcher's program file its icon on Windows.
//!
//! The icon is the game's own picture of the player's ship, so it is not in the repository:
//! `sb4-launcher --write-icon <game folder> launcher/icon.ico` makes it from the player's game
//! files, and the next build puts it into the program. Without that file the program has no
//! icon of its own (its window still shows the ship, read from the game as it starts).

mod icon_resource;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=icon_resource.rs");
    icon_resource::embed(std::path::Path::new("icon.ico"));
}
