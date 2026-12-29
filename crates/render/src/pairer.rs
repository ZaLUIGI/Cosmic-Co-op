//! Matches a game frame's draws with those of the frame before it ([`Pairing`]) on a thread of
//! its own. A game frame comes a few milliseconds before its turn (see `Pace::start_time` in
//! `window.rs`), and the pictures before it go on being drawn until then; matching the draws
//! takes one to two milliseconds, which came between the last picture of one game frame and the
//! first of the next as long as the thread that draws did it.

use crate::interpolate::{Motion, Pairing};
use sb4_gx::Frame;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

struct Job {
    number: u64,
    before: Arc<Frame>,
    frame: Arc<Frame>,
    camera: Option<Motion>,
}

/// What was asked for last: which job, and of which frames.
struct Asked {
    number: u64,
    before: Arc<Frame>,
    frame: Arc<Frame>,
}

#[derive(Default)]
pub struct Pairer {
    /// The thread's work and what it has done, from the first frame it is asked for.
    thread: Option<(Sender<Job>, Receiver<(u64, Pairing)>)>,
    jobs: u64,
    asked: Option<Asked>,
}

impl Pairer {
    /// Has `frame` matched with the one `before` it, if that was not asked already. `camera`: how
    /// the camera moved between the two frames before (see [`Pairing::new`]).
    pub fn ask(&mut self, before: &Arc<Frame>, frame: &Arc<Frame>, camera: Option<Motion>) {
        if self.asked.as_ref().is_some_and(|asked| asked.is_of(before, frame)) {
            return;
        }
        self.asked = None;
        if self.thread.is_none() {
            self.thread = start();
        }
        let Some((jobs, _)) = &self.thread else { return };
        self.jobs += 1;
        let job = Job { number: self.jobs, before: before.clone(), frame: frame.clone(), camera };
        // (One that cannot be sent finds the thread come to an end: the next ask makes it again.)
        let sent = jobs.send(job).is_ok();
        if sent {
            self.asked = Some(Asked { number: self.jobs, before: before.clone(), frame: frame.clone() });
        } else {
            self.thread = None;
        }
    }

    /// The matching of `frame` with the one `before` it, waited for if it is being made; none if
    /// it was not asked for.
    pub fn take(&mut self, before: &Arc<Frame>, frame: &Arc<Frame>) -> Option<Pairing> {
        let asked = self.asked.take().filter(|asked| asked.is_of(before, frame))?;
        let (_, done) = self.thread.as_ref()?;
        loop {
            match done.recv() {
                Ok((number, pairing)) if number == asked.number => return Some(pairing),
                // One asked for that was not needed after all.
                Ok(_) => {}
                // The thread came to an end (it panicked): whoever asks makes it, and finds why.
                Err(_) => {
                    self.thread = None;
                    return None;
                }
            }
        }
    }
}

impl Asked {
    fn is_of(&self, before: &Arc<Frame>, frame: &Arc<Frame>) -> bool {
        Arc::ptr_eq(&self.before, before) && Arc::ptr_eq(&self.frame, frame)
    }
}

fn start() -> Option<(Sender<Job>, Receiver<(u64, Pairing)>)> {
    let (jobs, work) = channel::<Job>();
    let (send, done) = channel();
    let run = move || {
        for Job { number, before, frame, camera } in work {
            let pairing = Pairing::new(&before, &frame, camera.as_ref());
            // (Let go of first: the last to let go of a frame gives its buffers back.)
            drop((before, frame));
            if send.send((number, pairing)).is_err() {
                break;
            }
        }
    };
    std::thread::Builder::new().name("pairing".into()).spawn(run).ok().map(|_| (jobs, done))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Arc<Frame> {
        Arc::new(Frame::default())
    }

    /// Only what was asked for last is there to take, once, and only for its own two frames;
    /// what was asked for and not taken does not come in its place.
    #[test]
    fn a_matching_is_taken_for_the_frames_it_was_asked_for() {
        let (a, b, c) = (frame(), frame(), frame());
        let mut pairer = Pairer::default();
        assert!(pairer.take(&a, &b).is_none(), "nothing was asked for");
        pairer.ask(&a, &b, None);
        pairer.ask(&a, &b, None);
        assert_eq!(pairer.jobs, 1, "asked again for the same frames");
        assert!(pairer.take(&a, &b).is_some());
        assert!(pairer.take(&a, &b).is_none(), "taken already");
        // Asked for and not needed: the next one is the one that comes.
        pairer.ask(&a, &b, None);
        pairer.ask(&b, &c, None);
        assert!(pairer.take(&b, &c).is_some());
        pairer.ask(&a, &b, None);
        assert!(pairer.take(&b, &a).is_none(), "other frames than were asked for");
        // The frames are let go of, so that their buffers are used again.
        pairer.ask(&a, &c, None);
        assert!(pairer.take(&a, &c).is_some());
        assert_eq!([&a, &b, &c].map(Arc::strong_count), [1, 1, 1]);
    }
}
