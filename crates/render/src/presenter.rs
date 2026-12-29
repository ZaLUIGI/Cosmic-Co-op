//! Pictures handed to the screen at even times, from a thread and a queue of their own.
//!
//! While the scene is path traced one picture of each game frame is traced, and takes most of the
//! graphics card's time for it (10 to 13 of 16.7 ms on a Radeon RX 7900 XT at 3424x1346); the two
//! between the game's frames are made from it in a millisecond each. The card does one after
//! another, so they came off it in a clump: one, two, three within 3 ms, then nothing for 11 to
//! 14. The counter said 175 pictures a second, and the eye saw little more than the game's sixty.
//! The pictures were right for the times they were drawn for; they were shown at others.
//!
//! Here a picture made in time waits for its turn: [`Presenter`] takes each once the card is done
//! with it and hands it over as long after the one before as the game frame's pictures are apart.
//! It presents from another queue than the game's, as the next traced picture is on the card by
//! then, and a present given to the same queue would wait for it. The first picture of a game
//! frame is shown when it is done, as before (nothing is held back that is the newest there is);
//! those between move into the time the card needs for the next.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ash::vk;

/// Pictures handed over and not yet presented, at most: a game frame's three, and the next one's
/// first. (Each holds an image of the swapchain, which has [`EXTRA_IMAGES`] more for it.)
const MOST: usize = 4;

/// How many more images a swapchain has whose pictures are presented here.
pub(crate) const EXTRA_IMAGES: u32 = 2;

/// Pictures are shown this much closer together than a game frame's share of its time, so that a
/// line that has formed (a slow picture, a late game frame) goes again.
const CLOSER: f64 = 0.97;

/// A picture to present.
struct Job {
    swapchain: vk::SwapchainKHR,
    image: u32,
    /// Signalled by the card with the picture done, as the present waits for.
    rendered: vk::Semaphore,
    /// Signalled too, for the thread to know when that was.
    done: vk::Fence,
    /// How long after the picture before it is shown, at the soonest.
    apart: Duration,
}

/// What a present came to, as Vulkan says it: the swapchain should be made again, or why not.
pub(crate) type Outcome = Result<bool, vk::Result>;

#[derive(Default)]
struct State {
    jobs: VecDeque<Job>,
    /// The thread has taken a picture and not yet presented it.
    working: bool,
    end: bool,
    /// Fences not in use.
    fences: Vec<vk::Fence>,
    /// The worst a present came to since it was last asked for.
    outcome: Option<Outcome>,
    /// When pictures were presented, for the frame log (development aid).
    times: Option<Vec<Instant>>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// Held while the swapchain is used: its images are taken by the drawing thread, and only one
    /// thread may use a swapchain at a time.
    swapchain: Mutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) struct Presenter {
    shared: Arc<Shared>,
    device: ash::Device,
    /// The family of the queue presents are given to.
    pub family: u32,
    present: ash::khr::swapchain::Device,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Presenter {
    /// A presenter on `queue` (of `family`, which can present to the window), which nothing else uses.
    /// With `seen` (a development aid, `SB4_PRESENT_SEEN`), the times noted for the frame log are
    /// when each picture came up on the screen, which the thread then waits for.
    pub(crate) fn new(instance: &ash::Instance, device: &ash::Device, family: u32, queue: vk::Queue, seen: Option<ash::khr::present_wait::Device>) -> Result<Presenter, String> {
        let mut state = State::default();
        for _ in 0..MOST + 2 {
            let fence = unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None) }.map_err(|e| format!("a fence for the presenter: {e}"))?;
            state.fences.push(fence);
        }
        let shared = Arc::new(Shared { state: Mutex::new(state), changed: Condvar::new(), swapchain: Mutex::new(()) });
        let present = ash::khr::swapchain::Device::new(instance, device);
        let mine = (shared.clone(), device.clone(), present.clone());
        let thread = std::thread::Builder::new()
            .name("present".into())
            .spawn(move || run(&mine.0, &mine.1, &mine.2, queue, seen))
            .map_err(|e| format!("the presenter's thread: {e}"))?;
        Ok(Presenter { shared, device: device.clone(), family, present, thread: Some(thread) })
    }

    /// Held while anything else is done with a swapchain the thread presents on.
    pub(crate) fn using(&self) -> MutexGuard<'_, ()> {
        lock(&self.shared.swapchain)
    }

    /// The next image of `swapchain`, as `vkAcquireNextImageKHR` gives it: waited for in short
    /// turns, as the thread that frees one needs the swapchain for it.
    pub(crate) fn acquire(&self, swapchain: vk::SwapchainKHR, acquired: vk::Semaphore) -> Outcome1 {
        loop {
            let taken = {
                let _using = lock(&self.shared.swapchain);
                unsafe { self.present.acquire_next_image(swapchain, 0, acquired, vk::Fence::null()) }
            };
            match taken {
                Err(vk::Result::NOT_READY | vk::Result::TIMEOUT) => {}
                other => return other,
            }
            let state = lock(&self.shared.state);
            let _ = self.shared.changed.wait_timeout(state, Duration::from_micros(200));
        }
    }

    /// Has the picture on `image` of `swapchain` presented once the card is done with all that
    /// `queue` (the game's) was given so far, `apart` after the picture before at the soonest.
    pub(crate) fn hand(&self, queue: vk::Queue, swapchain: vk::SwapchainKHR, image: u32, rendered: vk::Semaphore, apart: Duration) -> Outcome {
        let done = {
            let mut state = lock(&self.shared.state);
            loop {
                if state.jobs.len() < MOST
                    && let Some(fence) = state.fences.pop()
                {
                    break fence;
                }
                state = self.shared.changed.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        // (Nothing to do, and a fence that tells when all before it is done: the picture's own is
        // the renderer's, which starts it anew when it likes.)
        if let Err(e) = unsafe { self.device.queue_submit(queue, &[], done) } {
            lock(&self.shared.state).fences.push(done);
            return Err(e);
        }
        let mut state = lock(&self.shared.state);
        state.jobs.push_back(Job { swapchain, image, rendered, done, apart });
        self.shared.changed.notify_all();
        state.outcome.take().unwrap_or(Ok(false))
    }

    /// Presents at once, from the game's own `queue`, a picture that has no turn to wait for: after
    /// those that wait still.
    pub(crate) fn at_once(&self, queue: vk::Queue, info: &vk::PresentInfoKHR) -> Outcome {
        self.drain();
        let before = lock(&self.shared.state).outcome.take();
        let _using = lock(&self.shared.swapchain);
        let now = unsafe { self.present.queue_present(queue, info) };
        match before {
            Some(Err(e)) if now.is_ok() => Err(e),
            Some(Ok(true)) if now.is_ok() => Ok(true),
            _ => now,
        }
    }

    /// Waits until every picture handed over has been presented: before the swapchain is let go of,
    /// and before the whole device is waited for, which no queue may be used during.
    pub(crate) fn drain(&self) {
        let mut state = lock(&self.shared.state);
        while state.working || !state.jobs.is_empty() {
            state = self.shared.changed.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// What presents came to so far was of a swapchain that is let go of: it says nothing of the next (which
    /// was made again at once for it).
    pub(crate) fn forget_outcome(&self) {
        lock(&self.shared.state).outcome = None;
    }

    /// Development aid (the frame log): when pictures were presented since this was last asked.
    pub(crate) fn times(&self) -> Vec<Instant> {
        std::mem::take(lock(&self.shared.state).times.get_or_insert_default())
    }

    /// Ends the thread, with every picture presented: before the device goes.
    pub(crate) fn end(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        self.drain();
        lock(&self.shared.state).end = true;
        self.shared.changed.notify_all();
        let _ = thread.join();
        for fence in lock(&self.shared.state).fences.drain(..) {
            unsafe { self.device.destroy_fence(fence, None) };
        }
    }
}

/// An image taken: its index, and whether the swapchain should be made again.
type Outcome1 = Result<(u32, bool), vk::Result>;

/// When a picture is presented that was done at `done`: `apart` after the one before (`last`), or at
/// once where that has passed. `waiting` more wait behind it.
fn turn(last: Option<Instant>, done: Instant, apart: Duration, waiting: usize) -> Instant {
    // (Where a line has formed all the same, a game frame's worth behind, it goes in fewer steps.)
    let closer = if waiting >= 3 { 0.7 } else { CLOSER };
    last.map_or(done, |last| (last + apart.mul_f64(closer)).max(done))
}

fn run(shared: &Shared, device: &ash::Device, present: &ash::khr::swapchain::Device, queue: vk::Queue, seen: Option<ash::khr::present_wait::Device>) {
    let mut last: Option<Instant> = None;
    let mut number = 0u64;
    loop {
        let (job, waiting) = {
            let mut state = lock(&shared.state);
            loop {
                if let Some(job) = state.jobs.pop_front() {
                    state.working = true;
                    break (job, state.jobs.len());
                }
                if state.end {
                    return;
                }
                state = shared.changed.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        let finished = unsafe { device.wait_for_fences(&[job.done], true, u64::MAX) };
        wait_until(turn(last, Instant::now(), job.apart, waiting));
        let (swapchains, images, waits) = ([job.swapchain], [job.image], [job.rendered]);
        number += 1;
        let ids = [number];
        let mut present_ids = vk::PresentIdKHR::default().present_ids(&ids);
        let mut info = vk::PresentInfoKHR::default().wait_semaphores(&waits).swapchains(&swapchains).image_indices(&images);
        if seen.is_some() {
            info = info.push_next(&mut present_ids);
        }
        let outcome = {
            let _using = lock(&shared.swapchain);
            unsafe { present.queue_present(queue, &info) }
        };
        let mut now = Instant::now();
        last = Some(now);
        if let (Some(seen), Ok(_)) = (&seen, outcome) {
            let _ = unsafe { seen.wait_for_present(job.swapchain, number, 50_000_000) };
            now = Instant::now();
        }
        let mut state = lock(&shared.state);
        // (A fence that could not be waited for is not used again: the device is lost, and the
        // renderer is told.)
        if finished.is_ok() && unsafe { device.reset_fences(&[job.done]) }.is_ok() {
            state.fences.push(job.done);
        }
        let outcome = outcome.and_then(|again| finished.map(|()| again));
        state.outcome = Some(match (state.outcome.take(), outcome) {
            (Some(Err(e)), _) => Err(e),
            (Some(Ok(true)), Ok(_)) => Ok(true),
            (_, new) => new,
        });
        if let Some(times) = &mut state.times
            && times.len() < 1 << 20
        {
            times.push(now);
        }
        state.working = false;
        shared.changed.notify_all();
    }
}

/// Sleeps until `at`, the last bit awake: a sleep ends up to half a millisecond late.
fn wait_until(at: Instant) {
    const AWAKE: Duration = Duration::from_micros(600);
    loop {
        let left = at.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        if left > AWAKE {
            std::thread::sleep(left - AWAKE);
        } else {
            std::thread::yield_now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Game frames 16.7 ms apart, each with a picture that takes the card 11 ms and two that take
    /// 1.2 after it: shown as they are done, in clumps; at their turns, evenly, and the traced one
    /// never held back for long.
    #[test]
    fn a_game_frames_pictures_are_shown_evenly() {
        let start = Instant::now();
        let ms = |t: f64| start + Duration::from_secs_f64(t / 1000.0);
        let (mut last, mut shown, mut held) = (None, Vec::new(), 0.0f64);
        for frame in 0..60 {
            let began = 1000.0 / 60.0 * f64::from(frame);
            // (Some game frames' traced pictures take longer than others.)
            let traced = 11.0 + if frame % 7 == 3 { 0.8 } else { 0.0 };
            for (n, done) in [began + traced, began + traced + 1.2, began + traced + 2.4].into_iter().enumerate() {
                let at = turn(last, ms(done), Duration::from_secs_f64(1.0 / 180.0), 0);
                if n == 0 {
                    held = held.max((at - ms(done)).as_secs_f64() * 1000.0);
                }
                last = Some(at);
                shown.push(at);
            }
        }
        let gaps: Vec<f64> = shown.windows(2).skip(6).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
        assert!(gaps.iter().all(|&gap| (5.0..7.5).contains(&gap)), "{gaps:?}");
        assert!(held < 1.0, "a traced picture was held back {held:.2} ms");
    }

    /// A picture that comes late is shown at once, and a line that has formed goes again.
    #[test]
    fn late_pictures_go_at_once_and_a_line_goes_again() {
        let now = Instant::now();
        let apart = Duration::from_millis(6);
        assert_eq!(turn(None, now, apart, 0), now);
        assert_eq!(turn(Some(now), now + Duration::from_millis(20), apart, 0), now + Duration::from_millis(20));
        assert!(turn(Some(now), now, apart, 3) < turn(Some(now), now, apart, 0));
        assert!(turn(Some(now), now, apart, 0) < now + apart);
    }
}
