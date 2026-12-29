//! Reads the controller as the game does, 60 times a second, and prints the Wii Remote it makes
//! whenever that changes: the buttons held, the shake, where the pointer is and how far the pad
//! leans. For checking a gamepad by hand (a Steam Controller's back buttons, its gyro and
//! trackpad): `cargo run -p sb4-input --example pad_watch -- [seconds] [--rumble]`. With
//! `--rumble` the motors run for a second at the start. SDL's library is looked for beside the
//! program, as the game's is (on Windows copy `SDL3.dll` into `target/debug/examples`).

use sb4_input::button;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds: u64 = args.iter().find_map(|a| a.parse().ok()).unwrap_or(30);
    let rumble = args.iter().any(|a| a == "--rumble");
    // (Steam, where it runs, is told to leave a Steam Controller alone, as the game tells it: if
    // this is broken off, the launcher finds the note and puts Steam back.)
    if let Some(folder) = sb4_settings::Settings::default_path().parent() {
        sb4_input::steam::keep_note_in(folder, true);
    }
    sb4_input::focus(true);
    // The first read starts SDL on its own thread; it takes a moment to see the gamepads.
    for _ in 0..20 {
        sb4_input::sample();
        std::thread::sleep(Duration::from_millis(50));
    }
    println!(
        "gamepad: {:?}, in use: {:?}",
        sb4_input::pad_name(),
        sb4_input::device()
    );
    if rumble {
        println!("rumble for a second");
        sb4_input::rumble(true);
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            sb4_input::sample();
            std::thread::sleep(Duration::from_millis(16));
        }
        sb4_input::rumble(false);
        sb4_input::stop_rumble();
    }
    let names = [
        (button::A, "A"),
        (button::B, "B"),
        (button::ONE, "1"),
        (button::TWO, "2"),
        (button::PLUS, "+"),
        (button::MINUS, "-"),
        (button::UP, "Up"),
        (button::DOWN, "Down"),
        (button::LEFT, "Left"),
        (button::RIGHT, "Right"),
        (button::Z, "Z"),
        (button::C, "C"),
    ];
    let start = Instant::now();
    let mut last = String::new();
    while start.elapsed() < Duration::from_secs(seconds) {
        let r = sb4_input::sample();
        let held: Vec<&str> = names
            .iter()
            .filter(|(bit, _)| r.buttons & bit != 0)
            .map(|(_, name)| *name)
            .collect();
        // (Plus 0, so that -0 is printed as 0 and does not count as a change.)
        let round = |v: f32| (v * 10.0).round() / 10.0 + 0.0;
        let pointer = r.pointer.map(|p| [round(p[0]), round(p[1])]);
        let stick = [round(r.stick[0]), round(r.stick[1])];
        let lean = r.lean.map(|l| [round(l[0]), round(l[1])]);
        let line = format!(
            "buttons {held:?} shake {} stick {stick:?} pointer {pointer:?} lean {lean:?} device {:?}",
            r.shake,
            sb4_input::device()
        );
        if line != last {
            println!("{:6.2}s {line}", start.elapsed().as_secs_f32());
            last = line;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    sb4_input::stop_rumble();
    sb4_input::steam::give_back();
}
