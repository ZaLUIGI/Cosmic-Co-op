//! Prints every message that changes for the controller in use, as the game has it and for each
//! kind of controller, and those left as they are with the reason: a development aid for checking
//! the rewriting against a version's message files (the output holds the game's text, so it
//! stays out of the repository).
//!
//!     cargo run --release -p sb4-look --example messages -- <the game's extracted folder>

fn main() {
    let Some(folder) = std::env::args().nth(1) else {
        eprintln!("usage: messages <the game's extracted folder>");
        std::process::exit(2);
    };
    let Some(game) = sb4_look::gamefiles::GameDir::locate(std::path::Path::new(&folder)) else {
        eprintln!("no game files in {folder}");
        std::process::exit(1);
    };
    print!("{}", sb4_look::messages::Rewrites::read(&game).dump());
}
