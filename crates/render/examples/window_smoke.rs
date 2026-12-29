//! Opens the game's window and renderer with no game behind them, and feeds it synthetic frames
//! at 60 a second: the picture's colour moves through the spectrum and three boxes move across
//! it. For checking the macOS and Linux windows by eye (and, with `--dump`, by the pictures it
//! writes):
//!
//! `cargo run -p sb4-render --example window_smoke -- [--mode windowed|borderless|fullscreen]
//! [--seconds N] [--size WxH] [--vsync] [--low-latency] [--dump DIR]`
//!
//! `--vsync` turns VSync on, and `--low-latency` both it and low latency, as the game's settings do.

#[cfg(not(windows))]
fn main() {
    use sb4_gx::frame::{Clear, Command, CopyFilter, Rect};
    use sb4_gx::Frame;
    use sb4_settings::{DisplaySettings, WindowMode};
    use std::time::{Duration, Instant};

    let mut mode = WindowMode::Windowed;
    let mut seconds = 5u64;
    let mut dump = None;
    let (mut vsync, mut low_latency) = (false, false);
    let mut size = (1280u32, 720u32);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |what: &str| args.next().unwrap_or_else(|| usage(&format!("{what} needs a value")));
        match arg.as_str() {
            "--mode" => {
                mode = match value("--mode").as_str() {
                    "windowed" => WindowMode::Windowed,
                    "borderless" => WindowMode::Borderless,
                    "fullscreen" => WindowMode::Fullscreen,
                    other => usage(&format!("{other} is not a mode")),
                }
            }
            "--seconds" => seconds = value("--seconds").parse().unwrap_or_else(|_| usage("--seconds needs a number")),
            "--size" => {
                let text = value("--size");
                size = text
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                    .unwrap_or_else(|| usage("--size needs WIDTHxHEIGHT"));
            }
            "--vsync" => vsync = true,
            "--low-latency" => low_latency = true,
            "--dump" => dump = Some(std::path::PathBuf::from(value("--dump"))),
            other => usage(&format!("{other} is not a flag")),
        }
    }
    fn usage(why: &str) -> ! {
        eprintln!("window_smoke: {why}\nusage: window_smoke [--mode windowed|borderless|fullscreen] [--seconds N] [--size WxH] [--vsync] [--low-latency] [--dump DIR]");
        std::process::exit(2);
    }

    let game_files = std::env::temp_dir().join(format!("sb4-window-smoke-{}", std::process::id()));
    std::fs::create_dir_all(&game_files).expect("make the empty game files folder");
    let mut settings = sb4_render::example_settings();
    if vsync || low_latency {
        settings.vsync = sb4_settings::Vsync::On;
    }
    if low_latency {
        settings.reflex = sb4_settings::Reflex::On;
    }
    if let Some(dir) = &dump {
        std::fs::create_dir_all(dir).expect("make the dump folder");
        // A picture a second, from the second second on.
        settings.dump = Some(sb4_render::Dump { dir: dir.clone(), every: 60, from: 60, to: None, blend: None, steps: Vec::new() });
    }
    let options = sb4_render::Options {
        title: "FaceShip window smoke test".into(),
        settings,
        aspect_from_window: false,
        display: DisplaySettings { window_mode: mode, width: size.0, height: size.1, ..DisplaySettings::default() },
        validation: false,
        background: false,
        window_at: None,
        overlay: sb4_settings::PerformanceOverlay::Off,
        game_files: game_files.clone(),
        loading_pictures: game_files.join("loading"),
        vr: None,
        settings_file: None,
        hd_keys: None,
        hd_pack_built: false,
        texture_pack_files: None,
        menu_host: None,
        hdr_calibration: false,
        early_start: None,
    };
    let (display, mut sink) = match sb4_render::create(options) {
        Ok(made) => made,
        Err(e) => {
            eprintln!("window_smoke: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("window_smoke: picture {:.3}:1, monitor at {:?} Hz", display.aspect(), display.refresh_rate());

    std::thread::spawn(move || {
        let began = Instant::now();
        let frames = seconds * 60;
        for number in 1..=frames {
            let t = number as f32 / 60.0;
            // The clear colour walks round the colour wheel once in six seconds.
            let [r, g, b] = wheel(t / 6.0);
            let mut frame = Frame::default();
            let screen = Rect { x: 0, y: 0, width: 640, height: 480 };
            frame.commands.push(Command::Clear(Clear { rect: screen, color: [r, g, b, 255], clear_color: true, clear_alpha: true, depth: Some(1.0) }));
            // Three boxes, each moving at its own speed.
            for (i, color) in [[255, 255, 255, 255], [20, 20, 20, 255], [255, 60, 60, 255]].into_iter().enumerate() {
                let speed = 80.0 * (i as f32 + 1.0);
                let x = ((t * speed) % 1160.0 - 520.0).abs() as i32;
                let rect = Rect { x: x.min(540), y: 60 + 130 * i as i32, width: 100, height: 100 };
                frame.commands.push(Command::Clear(Clear { rect, color, clear_color: true, clear_alpha: true, depth: None }));
            }
            frame.commands.push(Command::Present { source: screen, filter: CopyFilter::NONE, gamma: 1.0 });
            frame.number = number;
            frame.picture = number;
            sink(frame);
            let next = began + Duration::from_secs_f64(number as f64 / 60.0);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
        eprintln!("window_smoke: {frames} frames sent in {:.2} s", began.elapsed().as_secs_f64());
        let _ = std::fs::remove_dir_all(&game_files);
        sb4_render::exit(0);
    });
    display.run()
}

/// A colour on the colour wheel, `turn` of the way round it (0 to 1 is once round), not too dark
/// and not too bright.
#[cfg(not(windows))]
fn wheel(turn: f32) -> [u8; 3] {
    let channel = |offset: f32| {
        let part = (turn.fract() * 6.0 + offset).rem_euclid(6.0);
        let lit = (2.0 - part.min(6.0 - part)).clamp(0.0, 1.0);
        (40.0 + 160.0 * lit) as u8
    };
    [channel(0.0), channel(4.0), channel(2.0)]
}

#[cfg(windows)]
fn main() {
    println!("window_smoke is for macOS and Linux: it opens the game window they have.");
}
