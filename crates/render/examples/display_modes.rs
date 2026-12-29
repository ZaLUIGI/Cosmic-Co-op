//! Prints the display modes each display lists and the one a fullscreen setting would choose,
//! without switching anything: `cargo run -p sb4-render --example display_modes`, or with a
//! setting to try, `... -- 1920x1200 60` (pixels, then the refresh rate in Hz; 0 is the current one).
//! On Linux it prints the monitors as the settings list them, with what each is known by.

#[cfg(target_os = "macos")]
fn main() {
    use sb4_look::monitors::{self, Listed};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let asked = args.first().and_then(|a| a.split_once('x')).and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)));
    let refresh: Option<u32> = args.get(1).and_then(|a| a.parse().ok());

    let mut displays: Vec<(u32, String)> = monitors::enumerate().iter().filter_map(|m| Some((m.device.parse().ok()?, m.label.clone()))).collect();
    if displays.is_empty() {
        println!("(no display is active, perhaps asleep: the main display is read)");
        displays.push((monitors::main_display(), "main display".into()));
    }
    let hertz = |hz: f64| format!("{hz:.2}").trim_end_matches('0').trim_end_matches('.').to_string();
    let describe = |m: &Listed| {
        let scale = if m.scaled() { format!("scaled, {}x{} points", m.points.0, m.points.1) } else { "1:1".into() };
        format!("{}x{} at {} Hz ({scale}, mode {}{})", m.width, m.height, hertz(m.hertz), m.id, if m.usable { "" } else { ", not for the desktop" })
    };
    for (display, label) in displays {
        println!("\n{label} (display {display})");
        let Some(now) = monitors::desktop_mode(display) else {
            println!("  no current mode");
            continue;
        };
        println!("  desktop mode: {}", describe(&now.listed));
        let modes = monitors::list_modes(display);
        let mut sizes: Vec<(u32, u32)> = modes.iter().map(|m| (m.listed.width, m.listed.height)).collect();
        sizes.sort_by_key(|&(w, h)| std::cmp::Reverse((u64::from(w) * u64::from(h), w)));
        sizes.dedup();
        println!("  {} modes, {} sizes in pixels:", modes.len(), sizes.len());
        for (w, h) in &sizes {
            let rates: Vec<String> = modes.iter().filter(|m| (m.listed.width, m.listed.height) == (*w, *h)).map(|m| format!("{}{}", hertz(m.listed.hertz), if m.listed.scaled() { "s" } else { "" })).collect();
            println!("    {w}x{h}: {} Hz", rates.join(", "));
        }
        println!("  (s: a scaled mode, whose points are fewer than its pixels)");
        let (nw, nh) = (now.listed.width, now.listed.height);
        let tries: Vec<(u32, u32, u32)> = match asked {
            Some((w, h)) => vec![(w, h, refresh.unwrap_or(0))],
            None => {
                let mut tries = vec![(nw, nh, 0), (nw, nh, 120), (nw, nh, 60), (nw, nh, 48), (nw, nh, 144), (1920, 1200, 0), (1920, 1080, 60), (1280, 720, 0), (1234, 567, 0)];
                tries.dedup();
                tries
            }
        };
        println!("  what a fullscreen setting would choose:");
        for (w, h, hz) in tries {
            let setting = format!("{w}x{h} at {}", if hz == 0 { "the current rate".to_string() } else { format!("{hz} Hz") });
            match monitors::find_mode(display, w, h, hz) {
                Some(mode) if mode.listed.same_picture(&now.listed) => println!("    {setting}: {}; the display is in it already, so it stays", describe(&mode.listed)),
                Some(mode) => println!("    {setting}: {}; the display would switch", describe(&mode.listed)),
                None => println!("    {setting}: no such mode, so borderless"),
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn main() {
    if let Err(e) = sb4_sdl::init(sb4_sdl::INIT_VIDEO).and_then(|()| sb4_look::monitors::read_through_sdl()) {
        eprintln!("display_modes: {e}");
        std::process::exit(1);
    }
    for monitor in sb4_look::monitors::enumerate() {
        let now = monitor.current;
        println!("\n{}{} (kept as \"{}\")", monitor.label, if monitor.primary { ", the primary one" } else { "" }, monitor.id);
        println!("  desktop mode: {}x{} at {} Hz", now.width, now.height, now.refresh);
        for (w, h) in monitor.resolutions() {
            let rates: Vec<String> = monitor.modes.iter().filter(|m| (m.width, m.height) == (w, h)).map(|m| m.refresh.to_string()).collect();
            println!("    {w}x{h}: {} Hz", rates.join(", "));
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    println!("display_modes is for macOS and Linux.");
}
