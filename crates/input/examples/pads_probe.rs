//! Reads the gamepads through the same code the game uses (SDL where its library is found,
//! gilrs otherwise) and prints the first one's name, if there is any. Run it by hand:
//! `cargo run -p sb4-input --example pads_probe`. SDL says which library it loaded on stderr.

fn main() {
    // The first read starts SDL on its own thread; it takes a moment to see the gamepads.
    for round in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        // Reading the controller is what reads the gamepads.
        sb4_input::sample();
        match sb4_input::pad_name() {
            Some(name) => println!("round {round}: gamepad {name:?}"),
            None => println!("round {round}: no gamepad"),
        }
    }
    sb4_input::stop_rumble();
    println!("done");
}
