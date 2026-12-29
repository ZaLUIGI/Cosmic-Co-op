//! How many pictures of a game frame are shown while the scene is path traced, judged by what they
//! take of the graphics card while they are shown.
//!
//! One picture of each game frame is traced and takes most of the card's time for it; those between
//! are made from it for a fraction. As many are shown as the card has time for, up to what the
//! screen shows. What another would cost cannot be told from what they cost now: a Radeon lowers
//! its clock as soon as it has time to spare. With one picture of a game frame shown, a traced
//! one took an RX 7900 XT 9.7 ms and one between 3.2; with three, 8.0 and 1.4, in the same place. A
//! rule that asked for room before it added one found none, and the game's sixty pictures a
//! second stayed all that was shown in places that had room for 175. So one more is tried, for a
//! third of a second, and kept if it fits.
//!
//! Nor does it say that no more fit where they take nearly all the time there is: the clock goes down
//! until they do. What says so is the game: its next frame is there already when the last is taken
//! up only where drawing holds it up.

use std::time::{Duration, Instant};

/// A game frame's pictures fit while they take no more than this share of the time between two, whatever
/// else: another frame of the game's may be waiting for some other reason.
const FITS: f32 = 0.9;
/// They are given up after this many game frames over it with another of the game's waiting (each
/// that finds none takes one off)…
const OVER_FOR: u32 = 8;
/// …or, whether one waits or not, after this many over this much, which cannot fit.
const FAR_OVER: f32 = 1.06;
const FAR_OVER_FOR: u32 = 24;
/// Traced pictures timed after a change before the count is judged: until then the average has
/// the costs of the count before in it, and the card its clock.
const SETTLED: u32 = 16;
/// The least and the most time before one more is tried again: twice as long after each try that
/// did not hold.
const LEAST_WAIT: Duration = Duration::from_secs(1);
const MOST_WAIT: Duration = Duration::from_secs(64);
/// One that was given up again within twice the wait before it, and this at least, did not hold.
const HELD_FOR: Duration = Duration::from_secs(4);
/// It is tried without the wait, but not in its first second and a half, where a traced picture costs
/// this much less than when it was given up: a lighter view.
const LIGHTER: f32 = 0.88;
const LIGHTER_AFTER: Duration = Duration::from_millis(1500);
/// Not tried where the pictures would take more than this many times the time there is, more
/// than a lowered clock makes of them…
const NO_USE: f32 = 2.2;
/// …nor, where the card has little time to spare now and its clock is up, more than this.
const BUSY: f32 = 0.8;
const NO_USE_BUSY: f32 = 1.02;

/// When fewer pictures were shown last, and what a traced one has cost since: a much lighter view than
/// that one is no reason to wait any longer before one more is tried.
#[derive(Debug, Default)]
pub(crate) struct GivenUp {
    at: Option<Instant>,
    /// What a traced picture cost once the count that fits had settled, after one more did not.
    cost: Option<f32>,
}

impl GivenUp {
    pub(crate) fn now(now: Instant) -> GivenUp {
        GivenUp { at: Some(now), cost: None }
    }

    /// One more is shown, or it is another scene: what the next that does not hold costs is found anew.
    pub(crate) fn forget(&mut self) {
        self.cost = None;
    }

    /// Whether the view is much lighter than when one more did not hold. Asked with what a traced
    /// picture takes on average, only once enough were timed since the count changed.
    pub(crate) fn lighter(&mut self, traced: f32, now: Instant) -> bool {
        let cost = *self.cost.get_or_insert(traced);
        traced < LIGHTER * cost && self.at.is_none_or(|at| now >= at + LIGHTER_AFTER)
    }
}

/// The count, and what it goes by.
#[derive(Debug)]
pub(crate) struct UnderLoad {
    shown: u32,
    over: u32,
    more_from: Option<Instant>,
    wait: Duration,
    added_at: Option<Instant>,
    given_up: GivenUp,
}

impl Default for UnderLoad {
    /// As many as the screen shows, to begin with: they are timed as they are shown.
    fn default() -> UnderLoad {
        UnderLoad { shown: u32::MAX, over: 0, more_from: None, wait: Duration::ZERO, added_at: None, given_up: GivenUp::default() }
    }
}

impl UnderLoad {
    /// Another scene: the wait the last one's tries left is its own.
    pub(crate) fn scene_anew(&mut self) {
        (self.more_from, self.wait, self.added_at) = (None, Duration::ZERO, None);
        self.given_up.forget();
    }

    /// How many pictures of the game frame that comes now are shown, of `most` the screen shows. A
    /// traced one takes the card `traced` milliseconds and one between `between` (the game's own
    /// frame drawn again for its copies counts as one), on average, `timed` traced ones having been
    /// timed since the count last changed; `period` milliseconds lie between two game frames. Another
    /// of the game's frames `waits` already: drawing holds the game up.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn count(&mut self, most: u32, traced: f32, between: f32, period: f32, timed: u32, waits: bool, now: Instant) -> u32 {
        let most = most.max(1);
        self.shown = self.shown.clamp(1, most);
        let takes = |shown: u32| if shown < 2 { traced } else { traced + between * shown as f32 };
        if timed < SETTLED {
            return self.shown;
        }
        let load = takes(self.shown) / period.max(0.1);
        // (Counted in shares of a game frame that waits.)
        let part = FAR_OVER_FOR / OVER_FOR;
        self.over = match (self.shown > 1 && load > FITS, waits, load > FAR_OVER) {
            (true, true, _) => self.over + part,
            (true, false, true) => self.over + 1,
            _ => self.over.saturating_sub(part),
        };
        if self.over >= FAR_OVER_FOR {
            // (One that was tried and did not hold makes the next wait twice as long; one that had held
            // for a while says nothing of the next.)
            let held = (2 * self.wait).clamp(HELD_FOR, Duration::from_secs(30));
            let tried = self.added_at.take().is_some_and(|at| now < at + held);
            self.wait = if tried { (2 * self.wait).clamp(LEAST_WAIT, MOST_WAIT) } else { LEAST_WAIT };
            (self.more_from, self.given_up) = (Some(now + self.wait), GivenUp::now(now));
            (self.shown, self.over) = (self.shown - 1, 0);
            return self.shown;
        }
        if self.over > 0 {
            return self.shown;
        }
        if self.shown < most {
            if self.given_up.lighter(traced, now) {
                // (What did not hold was of another view: nothing is waited for.)
                (self.more_from, self.wait) = (None, Duration::ZERO);
            }
            if self.more_from.is_none_or(|from| now >= from) && takes(self.shown + 1) < if load > BUSY { NO_USE_BUSY } else { NO_USE } * period {
                (self.shown, self.added_at) = (self.shown + 1, Some(now));
                self.given_up.forget();
            }
        }
        self.shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: f32 = 1000.0 / 60.0;

    /// A card that needs `traced` and `between` milliseconds with its clock up, and longer the less it
    /// has to do (a traced one up to 1.3 times, one between 2.5 times, about as measured), played for
    /// `seconds`: how many pictures of each game frame were shown.
    fn play(count: &mut UnderLoad, start: Instant, from: u32, seconds: u32, traced: f32, between: f32) -> Vec<u32> {
        let (mut timed, mut before) = (SETTLED, count.shown.min(3));
        (from * 60..(from + seconds) * 60)
            .map(|frame| {
                let load = (traced + if before > 1 { between * before as f32 } else { 0.0 }) / PERIOD;
                let idle = (0.9 - load).clamp(0.0, 0.5);
                let now = start + Duration::from_secs_f64(f64::from(frame) / 60.0);
                let shown = count.count(3, traced * (1.0 + 0.6 * idle), between * (1.0 + 3.0 * idle), PERIOD, timed, load > 1.0, now);
                timed = if shown == before { timed + 1 } else { 0 };
                before = shown;
                shown
            })
            .collect()
    }

    /// Where three pictures fit with the card's clock up, three are shown, from the start and
    /// again after a heavier view, however long they seem to take while fewer are shown.
    #[test]
    fn what_fits_under_load_is_shown_though_it_seems_not_to_with_the_clock_down() {
        let (start, mut count) = (Instant::now(), UnderLoad::default());
        assert!(play(&mut count, start, 0, 10, 8.0, 1.4).iter().all(|&n| n == 3));
        // (A view that takes 14.8 ms a traced picture: one fits, and with the clock up as it is, two
        // are seen not to.)
        let heavy = play(&mut count, start, 10, 10, 14.8, 1.6);
        assert!(heavy[150..].iter().all(|&n| n == 1), "{heavy:?}");
        // Lighter again: three are back in two seconds.
        let light = play(&mut count, start, 20, 10, 8.0, 1.4);
        assert!(light[120..].iter().all(|&n| n == 3), "{:?}", light.iter().position(|&n| n == 3));
    }

    /// Where two fit and three do not, two are shown, and three are tried less and less often.
    #[test]
    fn a_picture_that_does_not_fit_is_tried_less_and_less_often() {
        let (start, mut count) = (Instant::now(), UnderLoad::default());
        let shown = play(&mut count, start, 0, 240, 12.6, 1.4);
        let tries = |range: std::ops::Range<usize>| shown[range].windows(2).filter(|w| w[1] > w[0]).count();
        assert!(shown.iter().all(|&n| n >= 2));
        assert!(tries(0..3600) >= 2 && tries(10800..14400) <= 2, "{} then {}", tries(0..3600), tries(10800..14400));
        let three = shown[3600..].iter().filter(|&&n| n == 3).count();
        assert!(three * 20 < shown.len() - 3600, "{three} game frames of {} had three", shown.len() - 3600);
        // Another scene has none of its waits.
        count.scene_anew();
        assert!(play(&mut count, start, 240, 1, 8.0, 1.4).contains(&3));
    }

    /// A view much lighter than the one that one more did not hold in ends the wait, but not the card's
    /// first pictures after it, nor a view that costs about as much.
    #[test]
    fn a_much_lighter_view_ends_the_wait() {
        let start = Instant::now();
        let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
        let mut given_up = GivenUp::now(start);
        assert!(!given_up.lighter(10.0, at(0.3)), "what it costs is noted first");
        assert!(!given_up.lighter(8.0, at(1.0)), "too soon after");
        assert!(!given_up.lighter(9.0, at(3.0)), "about as heavy");
        assert!(given_up.lighter(8.0, at(3.0)));
        given_up.forget();
        assert!(!given_up.lighter(8.0, at(4.0)), "noted anew");
        assert!(!given_up.lighter(8.0, at(9.0)));
    }

    /// Pictures that take nearly all the time there is, the clock as low as that allows, are kept while the
    /// game is not held up, and given up in a fifth of a second where it is.
    #[test]
    fn a_full_card_is_not_too_full_until_the_game_waits() {
        let (now, mut count) = (Instant::now(), UnderLoad::default());
        for _ in 0..600 {
            assert_eq!(count.count(3, 9.8, 2.2, PERIOD, 100, false, now), 3);
        }
        // (A frame of the game's that waits now and then is another matter.)
        for frame in 0..600 {
            assert_eq!(count.count(3, 9.8, 2.2, PERIOD, 100, frame % 4 == 0, now), 3);
        }
        for _ in 0..OVER_FOR {
            count.count(3, 9.8, 2.2, PERIOD, 100, true, now);
        }
        assert_eq!(count.shown, 2);
    }

    /// Hopeless is not tried, and a screen that shows one picture of a game frame gets one.
    #[test]
    fn no_more_than_the_screen_shows_nor_what_cannot_fit() {
        let now = Instant::now();
        let mut count = UnderLoad::default();
        assert_eq!(count.count(1, 3.0, 0.5, PERIOD, 100, false, now), 1);
        for second in 0..30 {
            let now = now + Duration::from_secs(second);
            assert_eq!(count.count(3, 40.0, 5.0, PERIOD, 100, true, now), 1);
        }
    }
}
