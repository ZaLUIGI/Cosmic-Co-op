//! Frame-time statistics: what the renderer records about each frame it shows, and the numbers
//! the overlay makes of them.

/// Frames kept: about 20 seconds at 200 a second.
const CAPACITY: usize = 4096;

/// How far back the averages, the worst frame and the lows reach, in microseconds.
pub const LOW_WINDOW_US: u64 = 8_000_000;
/// How far back the frame rate shown "now" and the time split reach.
pub const RECENT_US: u64 = 1_000_000;

/// What one shown frame cost, in milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// When it was presented, in [`crate::now_us`] time.
    pub at_us: u64,
    /// Time since the frame before was presented.
    pub interval_ms: f32,
    /// Time the render thread spent working on it, not counting waits.
    pub cpu_ms: f32,
    /// Time the render thread spent waiting (for the GPU to finish an older frame, for a
    /// swapchain image, for the screen).
    pub wait_ms: f32,
    /// Made by frame generation between two pictures the game drew, not drawn by the renderer.
    pub generated: bool,
}

/// A ring of the last frames shown, and of the graphics card's time on the last frames it
/// finished (which arrives a frame or two late).
pub struct FrameStats {
    frames: Vec<Frame>,
    /// Where the oldest frame is once the ring is full, which is where the next one goes.
    next: usize,
    gpu: Vec<(u64, f32)>,
    gpu_next: usize,
}

impl Default for FrameStats {
    fn default() -> Self {
        FrameStats { frames: Vec::new(), next: 0, gpu: Vec::new(), gpu_next: 0 }
    }
}

fn push_ring<T>(ring: &mut Vec<T>, next: &mut usize, value: T) {
    if ring.len() < CAPACITY {
        ring.push(value);
    } else {
        ring[*next] = value;
        *next = (*next + 1) % CAPACITY;
    }
}

/// A summary of the frames in a window of time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub frames: usize,
    /// Frames a second over the last [`RECENT_US`].
    pub fps_now: f32,
    /// Frames a second over the whole window.
    pub fps_average: f32,
    /// Pictures a second the renderer drew over the last [`RECENT_US`] (those frame generation
    /// made between them left out): what the screen gets when nothing is generated.
    pub drawn_fps: f32,
    /// The share of the pictures shown over the last [`RECENT_US`] that frame generation made, 0
    /// to 1.
    pub generated_share: f32,
    /// See [`low_fps`]: the average frame rate of the slowest 1% and 0.1% of frames.
    pub low_1: f32,
    pub low_01: f32,
    pub ms_now: f32,
    pub ms_average: f32,
    pub ms_worst: f32,
    /// Averages over the last [`RECENT_US`], per frame shown.
    pub cpu_ms: f32,
    pub wait_ms: f32,
    pub gpu_ms: f32,
}

/// The "1% low" frame rate: the frames in the window are sorted by length, and the slowest
/// `share` of them (at least one frame) are averaged by their frame time; the result is that
/// average expressed as a frame rate. This is the "average of the slowest 1%" definition, not
/// the 99th-percentile one, so a single long hitch moves it by how long it was, not only by
/// where it falls. `sorted_ms` must be sorted from the shortest frame to the longest.
pub fn low_fps(sorted_ms: &[f32], share: f32) -> f32 {
    if sorted_ms.is_empty() {
        return 0.0;
    }
    let count = ((sorted_ms.len() as f32 * share).ceil() as usize).clamp(1, sorted_ms.len());
    let worst = &sorted_ms[sorted_ms.len() - count..];
    let mean = worst.iter().sum::<f32>() / count as f32;
    if mean > 0.0 { 1000.0 / mean } else { 0.0 }
}

/// Which of the `pictures` shown since the last report are the renderer's own, when it drew
/// `drawn` pictures in that time (at least one if it drew any): the drawn ones are spread evenly
/// among them, the last of all being the newest, which is drawn whenever anything was.
/// `true` marks a generated picture.
pub fn generated_flags(pictures: u32, drawn: u32) -> Vec<bool> {
    let drawn = drawn.min(pictures);
    let mut flags = vec![true; pictures as usize];
    for k in 0..drawn {
        // The k-th drawn picture is the last of its share of the pictures.
        let at = ((u64::from(k) + 1) * u64::from(pictures)).div_ceil(u64::from(drawn)) - 1;
        flags[at as usize] = false;
    }
    flags
}

impl FrameStats {
    pub fn push(&mut self, frame: Frame) {
        push_ring(&mut self.frames, &mut self.next, frame);
    }

    pub fn push_gpu(&mut self, at_us: u64, gpu_ms: f32) {
        push_ring(&mut self.gpu, &mut self.gpu_next, (at_us, gpu_ms));
    }

    pub fn clear(&mut self) {
        *self = FrameStats::default();
    }

    /// The frames, oldest first.
    fn ordered(&self) -> impl DoubleEndedIterator<Item = &Frame> {
        let (newer, older) = self.frames.split_at(self.next.min(self.frames.len()));
        older.iter().chain(newer)
    }

    /// The frames of the last `window_us` before `now_us`, oldest first.
    pub fn recent(&self, now_us: u64, window_us: u64) -> Vec<Frame> {
        let since = now_us.saturating_sub(window_us);
        self.ordered().copied().filter(|f| f.at_us >= since).collect()
    }

    /// The last `count` frames' lengths in milliseconds, oldest first, for the graph.
    pub fn last_intervals(&self, count: usize) -> Vec<f32> {
        let mut out: Vec<f32> = self.ordered().rev().take(count).map(|f| f.interval_ms).collect();
        out.reverse();
        out
    }

    pub fn summary(&self, now_us: u64) -> Summary {
        let window = self.recent(now_us, LOW_WINDOW_US);
        let mut s = Summary { frames: window.len(), ..Summary::default() };
        let Some(last) = window.last() else { return s };
        // The first frame's interval reaches back before the window, so rates count from its end.
        let span = |frames: &[Frame]| -> f32 {
            match (frames.first(), frames.last()) {
                (Some(a), Some(b)) if frames.len() > 1 && b.at_us > a.at_us => {
                    (frames.len() - 1) as f32 * 1_000_000.0 / (b.at_us - a.at_us) as f32
                }
                _ => 0.0,
            }
        };
        s.fps_average = span(&window);
        let recent: Vec<Frame> = window.iter().copied().filter(|f| f.at_us + RECENT_US >= last.at_us).collect();
        let recent: Vec<Frame> = if recent.len() > 1 { recent } else { window.clone() };
        s.fps_now = span(&recent);
        let drawn: Vec<Frame> = recent.iter().copied().filter(|f| !f.generated).collect();
        s.drawn_fps = span(&drawn);
        s.generated_share = recent.iter().filter(|f| f.generated).count() as f32 / recent.len() as f32;
        s.ms_now = last.interval_ms;
        s.ms_average = window.iter().map(|f| f.interval_ms).sum::<f32>() / window.len() as f32;
        s.ms_worst = window.iter().map(|f| f.interval_ms).fold(0.0, f32::max);
        let mut sorted: Vec<f32> = window.iter().map(|f| f.interval_ms).collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        s.low_1 = low_fps(&sorted, 0.01);
        s.low_01 = low_fps(&sorted, 0.001);
        s.cpu_ms = recent.iter().map(|f| f.cpu_ms).sum::<f32>() / recent.len() as f32;
        s.wait_ms = recent.iter().map(|f| f.wait_ms).sum::<f32>() / recent.len() as f32;
        let since = now_us.saturating_sub(RECENT_US);
        let gpu: Vec<f32> = self.gpu.iter().filter(|(at, _)| *at >= since).map(|(_, ms)| *ms).collect();
        if !gpu.is_empty() {
            s.gpu_ms = gpu.iter().sum::<f32>() / gpu.len() as f32;
        }
        s
    }

    /// The share of the last `window_us` the graphics card was busy with the game's frames, 0 to
    /// 1: the time it reported for them over the time that passed.
    pub fn gpu_busy_share(&self, now_us: u64, window_us: u64) -> Option<f32> {
        let since = now_us.saturating_sub(window_us);
        let recent: Vec<&(u64, f32)> = self.gpu.iter().filter(|(at, _)| *at >= since).collect();
        let (first, last) = (recent.iter().map(|(at, _)| *at).min()?, recent.iter().map(|(at, _)| *at).max()?);
        if last <= first {
            return None;
        }
        // The first frame's work started before the span.
        let busy: f32 = recent.iter().map(|(_, ms)| *ms).sum::<f32>() - recent.iter().find(|(at, _)| *at == first).map_or(0.0, |(_, ms)| *ms);
        Some((busy * 1000.0 / (last - first) as f32).clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(ms: &[f32]) -> FrameStats {
        let mut stats = FrameStats::default();
        let mut at = 1_000_000u64;
        for &m in ms {
            at += (m * 1000.0) as u64;
            stats.push(Frame { at_us: at, interval_ms: m, cpu_ms: m / 2.0, wait_ms: m / 4.0, ..Frame::default() });
        }
        stats
    }

    #[test]
    fn low_is_the_average_of_the_slowest_share() {
        let mut ms = vec![10.0f32; 99];
        ms.push(110.0);
        ms.sort_by(|a, b| a.total_cmp(b));
        // The worst 1% of 100 frames is the one 110 ms frame.
        assert!((low_fps(&ms, 0.01) - 1000.0 / 110.0).abs() < 1e-3);
        // 0.1% of 100 frames is rounded up to one frame as well.
        assert!((low_fps(&ms, 0.001) - 1000.0 / 110.0).abs() < 1e-3);
        // With 200 frames, 1% is two: 110 and 10.
        let mut ms = vec![10.0f32; 199];
        ms.push(110.0);
        ms.sort_by(|a, b| a.total_cmp(b));
        assert!((low_fps(&ms, 0.01) - 1000.0 / 60.0).abs() < 1e-3);
        assert_eq!(low_fps(&[], 0.01), 0.0);
    }

    #[test]
    fn steady_frames_give_matching_numbers() {
        let stats = frames(&[5.0; 400]);
        let now = 1_000_000 + 400 * 5_000;
        let s = stats.summary(now);
        assert_eq!(s.frames, 400);
        assert!((s.fps_average - 200.0).abs() < 0.5, "{s:?}");
        assert!((s.fps_now - 200.0).abs() < 0.5, "{s:?}");
        assert!((s.low_1 - 200.0).abs() < 0.5 && (s.low_01 - 200.0).abs() < 0.5);
        assert_eq!((s.ms_now, s.ms_average, s.ms_worst), (5.0, 5.0, 5.0));
        assert!((s.cpu_ms - 2.5).abs() < 1e-4 && (s.wait_ms - 1.25).abs() < 1e-4);
    }

    #[test]
    fn a_hitch_shows_in_the_lows_and_the_worst() {
        let mut ms = vec![5.0f32; 1000];
        ms[500] = 80.0;
        let stats = frames(&ms);
        let now = stats.recent(u64::MAX, u64::MAX).last().unwrap().at_us;
        let s = stats.summary(now);
        assert_eq!(s.ms_worst, 80.0);
        // The slowest 1% is ten frames: the hitch and nine 5 ms frames.
        assert!((s.low_1 - 1000.0 / ((80.0 + 45.0) / 10.0)).abs() < 0.1, "{s:?}");
        assert!(s.low_01 < s.low_1 && s.low_1 < s.fps_average);
    }

    #[test]
    fn generated_pictures_are_told_from_drawn_ones() {
        // Nothing generated: every picture is drawn.
        assert_eq!(generated_flags(1, 1), [false]);
        assert_eq!(generated_flags(3, 3), [false, false, false]);
        // One generated between two drawn: the drawn one is the newest.
        assert_eq!(generated_flags(2, 1), [true, false]);
        assert_eq!(generated_flags(4, 2), [true, false, true, false]);
        // The screen's count ran behind the renderer's for a frame: two drawn, three shown.
        let flags = generated_flags(3, 2);
        assert_eq!(flags.iter().filter(|g| !**g).count(), 2);
        assert!(!flags[2]);
        // More drawn than shown cannot be: the shown ones are all drawn.
        assert_eq!(generated_flags(1, 2), [false]);
        assert!(generated_flags(0, 1).is_empty());
    }

    /// Frames at `ms` apart, every second one made by frame generation when `generating`.
    fn shown(ms: f32, count: usize, generating: bool) -> FrameStats {
        let mut stats = FrameStats::default();
        let mut at = 1_000_000u64;
        for i in 0..count {
            at += (ms * 1000.0) as u64;
            stats.push(Frame { at_us: at, interval_ms: ms, generated: generating && i % 2 == 0, ..Frame::default() });
        }
        stats
    }

    #[test]
    fn frame_generation_doubles_what_is_shown_and_not_what_is_drawn() {
        // 60 pictures a second drawn, 120 shown, a generated one before each drawn one.
        let stats = shown(1000.0 / 120.0, 480, true);
        let now = 1_000_000 + 480 * 8_333;
        let s = stats.summary(now);
        assert!((s.fps_now - 120.0).abs() < 0.5 && (s.fps_average - 120.0).abs() < 0.5, "{s:?}");
        assert!((s.drawn_fps - 60.0).abs() < 0.5, "{s:?}");
        assert!((s.generated_share - 0.5).abs() < 0.01, "{s:?}");
        // The frame time, the lows and the graph are of the pictures shown: 8.3 ms, not 16.7.
        assert!((s.ms_average - 1000.0 / 120.0).abs() < 0.01 && (s.low_1 - 120.0).abs() < 0.5, "{s:?}");
        // Without it the two are the same.
        let s = shown(1000.0 / 60.0, 240, false).summary(1_000_000 + 240 * 16_666);
        assert!((s.fps_now - 60.0).abs() < 0.5 && (s.drawn_fps - 60.0).abs() < 0.5 && s.generated_share == 0.0, "{s:?}");
    }

    #[test]
    fn frame_generation_pausing_shows_in_the_share() {
        // A second of generated pictures, then a menu: only the game's own, 60 a second.
        let mut stats = shown(1000.0 / 120.0, 120, true);
        let mut at = 1_000_000 + 120 * 8_333;
        for _ in 0..120 {
            at += 16_666;
            stats.push(Frame { at_us: at, interval_ms: 16.666, ..Frame::default() });
        }
        let s = stats.summary(at);
        assert!((s.fps_now - 60.0).abs() < 0.5 && (s.drawn_fps - 60.0).abs() < 0.5 && s.generated_share == 0.0, "{s:?}");
        // The average over the window still has both.
        assert!(s.fps_average > 60.0 && s.fps_average < 120.0, "{s:?}");
    }

    #[test]
    fn the_ring_keeps_the_newest_frames() {
        let mut stats = FrameStats::default();
        for i in 0..CAPACITY as u64 + 10 {
            stats.push(Frame { at_us: i, interval_ms: i as f32, ..Frame::default() });
        }
        let last = stats.last_intervals(3);
        assert_eq!(last, [(CAPACITY + 7) as f32, (CAPACITY + 8) as f32, (CAPACITY + 9) as f32]);
        assert_eq!(stats.last_intervals(100_000).len(), CAPACITY);
    }

    #[test]
    fn gpu_time_averages_and_busy_share() {
        let mut stats = frames(&[10.0; 100]);
        for i in 0..100u64 {
            stats.push_gpu(1_000_000 + i * 10_000, 4.0);
        }
        let now = 1_000_000 + 100 * 10_000;
        assert!((stats.summary(now).gpu_ms - 4.0).abs() < 1e-4);
        let busy = stats.gpu_busy_share(now, 2_000_000).unwrap();
        assert!((busy - 0.4).abs() < 0.01, "{busy}");
    }
}
