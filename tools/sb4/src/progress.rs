//! How far setup's work has got, read from what it prints: the progress lines RecompLauncher
//! reads from FaceShip's setup step (`sb4 prepare`, see `recomplauncher.rs`) come from here. (The
//! setup window reads the same lines its own way, for its bar and its log: `gui.rs`.)

use std::time::Instant;

/// How far setup's work has got, from what it prints. Each stage (and each step of the build)
/// has a part of the bar, as long as it usually takes: a step that tells how far it is (copying
/// the game's files) moves the bar as it says, and the others fill their part as time goes, never
/// quite to its end, so that the bar does not stand still through a long build.
#[derive(Default)]
pub(crate) struct Progress {
    pub(crate) stage: String,
    /// The bar as far as what was printed puts it.
    fraction: f32,
    /// The part of the bar the current stage or step fills, and how quickly (the time it takes to
    /// fill about two thirds of it), from when it began.
    part: (f32, f32),
    pace: f32,
    began: Option<Instant>,
    /// Whether the HD texture pack is built, which takes the longest.
    hd: bool,
    /// What setup said went wrong (its `error:` line), if it did.
    pub(crate) error: Option<String>,
}

impl Progress {
    pub(crate) fn new(hd: bool) -> Progress {
        Progress { hd, ..Progress::default() }
    }

    /// The bar as shown: what was printed, and the time spent in the current part.
    pub(crate) fn shown(&self) -> f32 {
        let (from, to) = self.part;
        let filled = match self.began {
            Some(began) if self.pace > 0.0 => from + (to - from) * (1.0 - (-began.elapsed().as_secs_f32() / self.pace).exp()),
            _ => 0.0,
        };
        self.fraction.max(filled).min(1.0)
    }

    /// The bar's part from here to `to`, filled as time goes at `pace` (0: only as printed).
    fn begin(&mut self, from: f32, to: f32, pace: f32) {
        self.fraction = self.fraction.max(self.shown()).max(from);
        self.part = (self.fraction, to.max(self.fraction));
        self.pace = pace;
        self.began = (pace > 0.0).then(Instant::now);
    }

    fn advance(&mut self, to: f32) {
        self.fraction = self.fraction.max(to.clamp(0.0, 1.0));
    }

    /// A line setup printed.
    pub(crate) fn line(&mut self, text: &str) {
        let line = text.trim_end();
        if line.trim().is_empty() {
            return;
        }
        if let Some(heading) = line.strip_prefix("== ") {
            let stage = match heading {
                "Installing what building needs" => {
                    self.begin(0.0, 0.12, 240.0);
                    "Installing what building needs"
                }
                "FaceShip's source" => {
                    self.begin(0.12, 0.14, 3.0);
                    "Unpacking FaceShip"
                }
                "The game's files" => {
                    self.begin(0.14, 0.25, 0.0);
                    "Copying the game's files"
                }
                "Building" => {
                    self.begin(0.25, 0.25, 0.0);
                    "Building"
                }
                "Done" => {
                    self.begin(1.0, 1.0, 0.0);
                    "Done"
                }
                // (The questions' headings, which setup prints before it does anything: they
                // are no stage of the work.)
                _ => return,
            };
            self.stage = stage.to_string();
        } else if let Some(rest) = line.strip_prefix("==> [")
            && let Some((_, what)) = rest.split_once("] ")
        {
            // The build's steps, by what they usually take.
            let now = self.fraction.max(self.shown());
            if what.starts_with("Recompiling") {
                self.begin(0.25, 0.30, 20.0);
            } else if what.starts_with("HD texture pack") {
                self.begin(0.30, 0.70, 1500.0);
            } else if what.starts_with("Building the launcher and the game") {
                self.begin(if self.hd { 0.70 } else { 0.30 }, if self.hd { 0.93 } else { 0.92 }, 240.0);
            } else if what.starts_with("Building the game and the launcher again") {
                self.begin(now, now + 0.04, 20.0);
            } else {
                self.begin(now, (now + 0.015).min(0.98), 10.0);
            }
            self.stage = what.to_string();
        } else if let Some(percent) = line.trim().strip_suffix('%').and_then(|n| n.trim().parse::<f32>().ok()) {
            let (from, to) = self.part;
            self.advance(from + (to - from) * percent / 100.0);
        } else if let Some(error) = line.strip_prefix("error: ") {
            self.error = Some(error.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn progress_follows_what_setup_prints() {
        let mut progress = Progress::default();
        // (A question's heading is no stage.)
        progress.line("== Where FaceShip goes");
        assert_eq!(progress.stage, "");
        progress.line("== The game's files");
        assert_eq!(progress.stage, "Copying the game's files");
        progress.line("  50%");
        assert!((progress.shown() - (0.14 + 0.11 * 0.5)).abs() < 1e-4);
        progress.line("== Building");
        progress.line("==> [1/5] Recompiling the game's code (game/code)");
        progress.line("==> [2/5] Building the launcher and the game (target/release, game/target/release)");
        assert_eq!(progress.stage, "Building the launcher and the game (target/release, game/target/release)");
        assert!(progress.shown() >= 0.30 && progress.shown() < 0.92);
        // A part fills as time goes, never past its end.
        progress.began = Some(Instant::now() - Duration::from_secs(100_000));
        assert!((progress.shown() - 0.92).abs() < 1e-3);
        // A stage never takes the bar back.
        progress.line("== FaceShip's source");
        assert!(progress.shown() > 0.9);
        progress.line("error: the build failed");
        assert_eq!(progress.error.as_deref(), Some("the build failed"));
        progress.line("== Done");
        assert!((progress.shown() - 1.0).abs() < 1e-6);
    }
}
