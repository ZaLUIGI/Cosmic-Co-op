//! Plays about a second of a quiet tone on the default output device, through the same
//! interface the game uses, and checks that the device took it. Meant for a person to run
//! on a machine with sound output: `cargo run -p sb4-audio --example sound_probe`.

use sb4_audio::output::{Output, Settings, devices};
use std::time::{Duration, Instant};

const RATE: u32 = 32_000;
/// Frames in each block, as the game hands them over (17.5 ms).
const BLOCK: usize = 560;
/// The tone's peak, of a full 32767: about 0.05, so that it is not startling.
const PEAK: f32 = 0.05;

fn main() {
    let names = devices();
    println!("output devices: {names:?}");
    let settings = Settings { volume: 0.5, effects: 1.0, device: String::new(), rear: false };
    let output = match Output::open(&settings) {
        Ok(output) => output,
        Err(e) => {
            eprintln!("could not open the default output device: {e}");
            std::process::exit(1);
        }
    };
    println!("playing on: {}", output.device());
    let mut phase = 0.0f32;
    let mut most_queued = 0;
    let started = Instant::now();
    // The blocks go out on a schedule of their own, so that the time each takes to make adds no drift.
    let mut due = started;
    while started.elapsed() < Duration::from_secs(1) {
        let block: Vec<[i16; 2]> = (0..BLOCK)
            .map(|_| {
                phase = (phase + 440.0 / RATE as f32).fract();
                let v = ((phase * std::f32::consts::TAU).sin() * PEAK * 32767.0) as i16;
                [v, v]
            })
            .collect();
        output.push(&block, RATE);
        most_queued = most_queued.max(output.queued());
        due += Duration::from_micros(BLOCK as u64 * 1_000_000 / RATE as u64);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    // Nothing more is pushed: what the device takes drains the queue.
    std::thread::sleep(Duration::from_millis(300));
    let left = output.queued();
    println!("most frames queued: {most_queued}, left after the tone: {left}");
    assert!(most_queued > 0, "nothing was queued");
    assert!(left < most_queued, "the device did not consume the queued sound");
    println!("the device's callback ran and took the sound");
}
