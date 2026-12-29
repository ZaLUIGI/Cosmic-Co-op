//! A development aid: a record of how long each frame of the launcher took, for finding what
//! makes its animations uneven. Off unless the launcher is started with `--frame-log <file.csv>`;
//! then every frame adds a line (seconds since the start, milliseconds since the last frame began,
//! milliseconds the frame's own work took on the drawing thread, the screen shown, how long a
//! refresh of the screen was taken to be (milliseconds, 0 for none) and who said so, and which parts
//! of the work took half a millisecond or more, with `held=` for how long a frame that was asked
//! for ahead of its time waited first and `still` for one drawn while the game runs, when nothing
//! moves (`still pads` where the next waits only as long as a read of the gamepads); and the frame's time of day in milliseconds since 1970, to
//! lay beside other programs' logs), written in batches so that the writing is not a
//! cost of its own. `--tour <seconds>` walks the screens
//! unattended, so that every one can be timed on a window nobody touches.

use crate::state::{Screen, Tab};
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

pub struct FrameLog {
    out: std::io::BufWriter<std::fs::File>,
    started: Instant,
    last: Option<Instant>,
    frame_began: Instant,
    /// Lines kept until a second has gone by, so that no frame pays for the file.
    pending: String,
    flushed: Instant,
    /// The parts of this frame's work that were long, and when the last part ended.
    parts: String,
    part_began: Instant,
    /// The time of day when the log was made, and the clock it was read with then.
    unix_origin_ms: f64,
    /// What the frame was paced by: the refresh in milliseconds, and where it came from.
    period_ms: f64,
    period_from: &'static str,
}

impl FrameLog {
    pub fn create(path: &Path) -> std::io::Result<FrameLog> {
        let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
        writeln!(out, "t,interval_ms,work_ms,screen,period_ms,period_from,unix_ms,parts")?;
        let now = Instant::now();
        Ok(FrameLog { out, started: now, last: None, frame_began: now, pending: String::new(), flushed: now, parts: String::new(), part_began: now, period_ms: 0.0, period_from: "none", unix_origin_ms: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0) })
    }

    /// A frame begins.
    pub fn begin(&mut self) {
        self.frame_began = Instant::now();
        self.part_began = self.frame_began;
        self.parts.clear();
    }

    /// What the frame is paced by: how long a refresh of the screen is taken to be, and who said.
    pub fn refresh(&mut self, period: Option<f64>, from: &'static str) {
        self.period_ms = period.map_or(0.0, |p| p * 1000.0);
        self.period_from = from;
    }

    /// Notes a word about how the frame was drawn among its parts.
    pub fn mark(&mut self, word: &str) {
        self.parts.push_str(word);
        self.parts.push(' ');
    }

    /// The frame was held back this long before it began, because it was asked for ahead of its
    /// time: noted among the parts as `held=`, from a tenth of a millisecond.
    pub fn held(&mut self, hold: Duration) {
        let ms = hold.as_secs_f64() * 1000.0;
        if ms >= 0.1 {
            use std::fmt::Write as _;
            let _ = write!(self.parts, "held={ms:.1} ");
        }
    }

    /// A part of the frame's work, named, has ended: it began where the last one ended.
    pub fn part(&mut self, name: &str) {
        let now = Instant::now();
        let ms = (now - self.part_began).as_secs_f64() * 1000.0;
        if ms >= 0.5 {
            use std::fmt::Write as _;
            let _ = write!(self.parts, "{name}={ms:.1} ");
        }
        self.part_began = now;
    }

    /// The frame's work is done. The first frame has no interval, and is left out.
    pub fn end(&mut self, screen: &str) {
        let now = Instant::now();
        if let Some(last) = self.last {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            use std::fmt::Write as _;
            let _ = writeln!(
                self.pending,
                "{:.4},{:.3},{:.3},{screen},{:.4},{},{:.1},{}",
                (self.frame_began - self.started).as_secs_f64(),
                ms(self.frame_began - last),
                ms(now - self.frame_began),
                self.period_ms,
                self.period_from,
                self.unix_origin_ms + (self.frame_began - self.started).as_secs_f64() * 1000.0,
                self.parts.trim_end(),
            );
        }
        self.last = Some(self.frame_began);
        if now - self.flushed >= Duration::from_secs(1) {
            self.flush();
            self.flushed = now;
        }
    }

    pub fn flush(&mut self) {
        let _ = self.out.write_all(self.pending.as_bytes());
        let _ = self.out.flush();
        self.pending.clear();
    }
}

impl Drop for FrameLog {
    fn drop(&mut self) {
        self.flush();
    }
}

/// The screens of the tour, each shown for as long as it is asked to be.
pub const TOUR: [(Screen, Option<Tab>); 8] = [
    (Screen::Home, None),
    (Screen::Files, None),
    (Screen::Settings, Some(Tab::Display)),
    (Screen::Settings, Some(Tab::Graphics)),
    (Screen::Settings, Some(Tab::Audio)),
    (Screen::Music, None),
    (Screen::Updates, None),
    (Screen::Home, None),
];

/// The name a screen is logged under.
pub fn screen_name(screen: Screen, tab: Tab) -> String {
    match screen {
        Screen::Home => "home".into(),
        Screen::Files => "files".into(),
        Screen::Music => "music".into(),
        Screen::Mods => "mods".into(),
        Screen::Updates => "updates".into(),
        Screen::Settings => format!("settings-{tab:?}").to_lowercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_frame_after_the_first_is_a_line_with_its_interval_and_work() {
        let path = std::env::temp_dir().join(format!("sb4-framelog-{}.csv", std::process::id()));
        let mut log = FrameLog::create(&path).unwrap();
        for _ in 0..3 {
            log.begin();
            log.refresh(Some(1.0 / 175.0), "mode");
            std::thread::sleep(Duration::from_millis(12));
            log.part("slow part");
            log.part("quick part");
            log.end("home");
        }
        drop(log);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "t,interval_ms,work_ms,screen,period_ms,period_from,unix_ms,parts");
        assert_eq!(lines.len(), 3, "the first frame has no interval: {text}");
        let fields: Vec<&str> = lines[1].split(',').collect();
        assert!(fields[2].parse::<f64>().unwrap() >= 12.0, "the work includes the sleep: {text}");
        assert_eq!(fields[3], "home");
        assert_eq!((fields[4], fields[5]), ("5.7143", "mode"), "the refresh and who said it: {text}");
        assert!(fields[6].parse::<f64>().unwrap() > 1.0e12, "the time of day: {text}");
        assert!(fields[7].starts_with("slow part="), "only parts of half a millisecond or more are named: {text}");
        assert!(!fields[7].contains("quick part"), "{text}");
    }

    #[test]
    fn the_tour_visits_every_screen_and_names_them() {
        let names: Vec<String> = TOUR.iter().map(|(screen, tab)| screen_name(*screen, tab.unwrap_or(Tab::Display))).collect();
        assert_eq!(names.first().map(String::as_str), Some("home"));
        for wanted in ["files", "music", "updates", "settings-graphics"] {
            assert!(names.iter().any(|n| n == wanted), "{wanted} in {names:?}");
        }
    }
}
