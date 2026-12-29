//! `cargo run -p sb4-presence --example standin -- <name> [hang] [log file]`: a stand-in Discord that runs until it is killed
//! and appends each frame it is sent to the log file (or prints it).

use sb4_presence::standin::{Mode, Standin};
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(name) = args.first() else {
        eprintln!("usage: standin <socket path or pipe name> [hang] [log file]");
        return;
    };
    let hang = args.get(1).is_some_and(|a| a == "hang");
    let mut log = args.get(2).and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok());
    let standin = Standin::start(name, if hang { Mode::Hang } else { Mode::Normal });
    let mut seen = 0;
    loop {
        let frames = standin.frames();
        for f in &frames[seen..] {
            let line = format!("opcode {} {}", f.opcode, f.json);
            match log.as_mut() {
                Some(file) => {
                    let _ = writeln!(file, "{line}");
                }
                None => println!("{line}"),
            }
        }
        seen = frames.len();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
