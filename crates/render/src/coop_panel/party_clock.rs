//! How the party's clock reads and moves: its words, and how it grows at the signals and over the last seconds.

/// Milliseconds a frame of the game's own clock lasts, and the frames the clock takes to grow, to stay grown and to shrink back.
const FRAME_MS: f32 = 1000.0 / 60.0;
const RAMP_MS: f32 = 8.0 * FRAME_MS;
const KEEP_MS: f32 = 100.0 * FRAME_MS;
/// The clock grows by half again at these times left, and stays grown from the last ten seconds.
const SIGNALS_MS: [f32; 4] = [300_000.0, 180_000.0, 60_000.0, 30_000.0];
const LAST_MS: f32 = 10_000.0;
/// A phase that begins this close to a signal does not signal it.
const BEGINNING_MS: f32 = 500.0;
pub const GROWTH: f32 = 0.5;

/// The clock as the game writes it, from the time left: minutes and seconds, the second not yet over counting.
pub fn clock_text(left_ms: u32) -> String {
    let secs = left_ms.div_ceil(1000);
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

fn ease(t: f32) -> f32 {
    0.5 - 0.5 * (t.clamp(0.0, 1.0) * std::f32::consts::PI).cos()
}

/// How the clock looks at a time left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Growth {
    /// From none to full: how much of its growth the clock has.
    pub grow: f32,
    /// The last ten seconds, when the clock turns warm.
    pub last: bool,
}

/// The clock's growth with `left_ms` of a phase `phase_ms` long left.
pub fn growth(left_ms: f32, phase_ms: f32) -> Growth {
    let mut now = Growth::default();
    for at in SIGNALS_MS {
        let since = at - left_ms;
        if since < 0.0 || since >= 2.0 * RAMP_MS + KEEP_MS || at > phase_ms - BEGINNING_MS {
            continue;
        }
        now.grow = if since < RAMP_MS {
            ease(since / RAMP_MS)
        } else if since < RAMP_MS + KEEP_MS {
            1.0
        } else {
            1.0 - ease((since - RAMP_MS - KEEP_MS) / RAMP_MS)
        };
    }
    if left_ms <= LAST_MS {
        now.grow = ease((LAST_MS - left_ms) / RAMP_MS);
        now.last = true;
    }
    now
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_counts_the_second_not_yet_over() {
        assert_eq!(clock_text(45_000), "00:45");
        assert_eq!(clock_text(44_001), "00:45");
        assert_eq!(clock_text(300_000), "05:00");
        assert_eq!(clock_text(61_000), "01:01");
        assert_eq!(clock_text(0), "00:00");
    }

    #[test]
    fn the_clock_grows_at_each_signal_and_shrinks_back() {
        let phase = 600_000.0;
        assert_eq!(growth(400_000.0, phase), Growth::default());
        assert_eq!(growth(300_000.0, phase).grow, 0.0);
        assert_eq!(growth(300_000.0 - RAMP_MS - 1.0, phase).grow, 1.0);
        assert!(growth(300_000.0 - RAMP_MS / 2.0, phase).grow > 0.4);
        assert_eq!(growth(300_000.0 - 2.0 * RAMP_MS - KEEP_MS - 1.0, phase), Growth::default());
    }

    #[test]
    fn a_signal_near_the_start_of_the_phase_is_left_out() {
        assert_eq!(growth(299_900.0, 300_000.0), Growth::default());
        assert!(growth(299_900.0 - RAMP_MS, 400_000.0).grow > 0.0);
    }

    #[test]
    fn the_last_ten_seconds_grow_and_turn_warm() {
        assert_eq!(growth(10_000.0, 45_000.0), Growth { grow: 0.0, last: true });
        assert_eq!(growth(0.0, 45_000.0), Growth { grow: 1.0, last: true });
        assert!(!growth(10_001.0, 45_000.0).last);
    }
}
