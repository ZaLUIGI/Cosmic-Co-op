//! Sound output on the host.
//!
//! The audio interface hands over a block of samples each time its DMA starts a buffer (every
//! 17.5 ms in this game), timed by the console's clock. A dedicated thread feeds the device
//! (WASAPI shared mode, event driven, on Windows; CoreAudio on macOS; SDL 3's stream on Linux, as
//! its thread asks) from a queue of those samples. It keeps the queue near a target length,
//! resampling to the device's rate and leaning up to 0.5 % faster or slower when the queue
//! drifts, so the two clocks never meet in a gap or a pile-up. If the queue runs dry (the game
//! stalled) the sound fades out and resumes once the queue has refilled.
//!
//! Sound the game has made is never thrown away to keep the delay short. When the device was
//! away for a while (its thread was not run, the stream was lost and opened again), what the
//! game made meanwhile waits in the queue and is caught up with afterwards: stretches of
//! silence in it are cut out first, and what is left is played a little faster until the delay
//! is back to normal. A sound that starts while the device is away is heard from its first
//! sample. Only more than a second of waiting sound (the game going on for seconds with nobody
//! listening) is cut, and then silence first and the oldest sound last.
//!
//! The game's own sound (and the remote's) can be hushed ([`Output::hush`]): it fades to
//! nothing within what is queued, and back in when the hush ends. That is how the game goes
//! quiet when it is held still for the settings menu, whose sounds play on, and how it is
//! muted while its window is in the background.
//!
//! What goes to the device is never a perfect silence ([`Awake`]): many of those a digital link
//! leads to mute on one, and take half a second to come back.
//!
//! The settings menu's interface sounds are added after that, on the same thread
//! ([`Output::play`], [`crate::oneshot`]): they play whatever the game's stream is doing, and
//! take no part in its pacing.

use crate::compress::Compress;
use crate::oneshot::{MAX_VOICES, OneShot, OneShots};
use crate::resample::{Frame, GameFrame, Resampler};
use crate::speaker::Speaker;

/// The Wii Remotes whose speakers are played: the first player's and the second player's.
pub const REMOTES: usize = 2;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct Settings {
    /// Linear gain, 0 to 1.
    pub volume: f32,
    /// The gain of the sounds played over the game's ([`Output::play`]), 0 to 1, before
    /// `volume`: the effects volume.
    pub effects: f32,
    /// The output device's name as the launcher lists it; empty for the system default.
    pub device: String,
    /// The game's back channels (the console's surround, see [`Output::push_with_rear`]) are to
    /// go to the device's rear speakers, where it has them; else they are folded into the front.
    pub rear: bool,
}

/// Samples waiting for the device, at the console's rate: front and back channels (see
/// [`GameFrame`]).
#[derive(Default)]
pub(crate) struct Queue {
    pub frames: VecDeque<GameFrame>,
    pub rate: u32,
    /// Size of the last block pushed, in frames.
    pub block: usize,
    /// While the game is fast-forwarded: what of its sound is played (see [`crate::compress`]).
    compress: Compress<4>,
}

impl Queue {
    /// The most queued input to allow before dropping the oldest: one second.
    fn limit(&self) -> usize {
        self.rate as usize
    }

    pub fn push(&mut self, samples: &[[i16; 2]], rate: u32) {
        self.push_with_rear(samples, &[], rate);
    }

    /// Queues `samples` with the back channels `rear` beside them (silent where it is shorter).
    pub fn push_with_rear(&mut self, samples: &[[i16; 2]], rear: &[[i16; 2]], rate: u32) {
        if rate != self.rate {
            self.frames.clear();
            self.compress.reset();
            self.rate = rate;
        }
        // Fast-forwarded, what is played comes a grain at a time: that is the block to keep
        // half of in hand, so that the queue never runs down to nothing between two grains.
        self.block = if self.compress.speed() > 1 { Compress::<4>::burst(rate) } else { samples.len() };
        let back = rear.iter().copied().chain(std::iter::repeat([0, 0]));
        let frames = samples.iter().zip(back).map(|(s, b)| [s[0], s[1], b[0], b[1]].map(|v| v as f32 / 32768.0));
        self.compress.process(frames, rate, &mut self.frames);
        // Too much waiting: silence goes first, and only then the oldest sound.
        let excess = self.frames.len().saturating_sub(self.limit());
        let excess = excess.saturating_sub(self.cut_silence(excess));
        self.frames.drain(..excess);
    }

    /// Cuts stretches of silence in the waiting sound down to a few milliseconds each, until
    /// `wanted` frames are gone or none is left to cut. Returns how many went. Nothing heard
    /// changes: what is cut is nothing, between two parts of the sound that stay as they were.
    pub fn cut_silence(&mut self, wanted: usize) -> usize {
        let frames = self.frames.make_contiguous();
        let silent = |f: &GameFrame| f.iter().all(|v| v.abs() <= SILENT);
        // Where to cut: the end of each long enough stretch, so that its start is kept.
        let mut cuts: Vec<(usize, usize)> = Vec::new();
        let mut cut = 0;
        let mut at = 0;
        while at < frames.len() && cut < wanted {
            let run = frames[at..].iter().take_while(|f| silent(f)).count();
            if run >= CUT_MIN {
                let take = (run - CUT_KEEP).min(wanted - cut);
                cuts.push((at + run - take, take));
                cut += take;
            }
            at += run.max(1);
        }
        if cuts.is_empty() {
            return 0;
        }
        let mut kept: Vec<GameFrame> = Vec::with_capacity(frames.len() - cut);
        let mut from = 0;
        for (start, len) in cuts {
            kept.extend_from_slice(&frames[from..start]);
            from = start + len;
        }
        kept.extend_from_slice(&frames[from..]);
        self.frames = kept.into();
        cut
    }

    /// The game runs at `speed` times its own from here on (1: its own): its sound comes that
    /// many times as fast, and that share of it is played.
    pub fn set_speed(&mut self, speed: u32) {
        self.compress.set_speed(speed);
    }

    /// How much to keep queued, in frames: half a block (blocks arrive whole) and 30 ms.
    fn target(&self) -> f64 {
        self.block as f64 * 0.5 + self.rate as f64 * 0.030
    }
}

/// Turns the queue into a steady stream at the device's rate.
/// Keeps the device awake through the game's silences. Monitors, televisions and receivers at the
/// end of an HDMI, DisplayPort or S/PDIF link, and wireless headphones, mute when nothing but zeros
/// comes in, and swallow the first half second or so of what comes next: the sound the game starts
/// with after a load, as on the way onto Starship Mario. So a silence is given a hiss a step or two of a
/// 16-bit sample high (some 90 dB below full, as the dither of a compact disc), far too quiet to hear.
pub(crate) struct Awake {
    seed: u32,
}

/// The highest the hiss goes, and how quiet a sample must be to be given it.
const HISS: f32 = 1.5 / 32768.0;

impl Awake {
    pub fn new() -> Awake {
        Awake { seed: 0x9E37_79B9 }
    }

    /// Fills the silences of `out`.
    pub fn over(&mut self, out: &mut [Frame]) {
        let mut random = || {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 17;
            self.seed ^= self.seed << 5;
            (self.seed >> 8) as f32 / 16_777_216.0
        };
        for v in out.iter_mut().flatten().filter(|v| v.abs() < HISS) {
            *v = (random() - random()) * HISS;
        }
    }
}

/// The rate the game makes its sound at. A stream is never opened at a lower one, whatever the
/// device's (a Bluetooth headset in its call mode has 16 or 8 kHz): the system brings it down to
/// the device's, with the filter that takes; stepping over samples here would fold what is above
/// the device's band back into it.
pub(crate) const GAME_RATE: u32 = 32_000;

pub(crate) struct Feeder {
    resampler: Resampler<4>,
    /// The game's sound for the device, before it is split for the device's channels.
    game: Vec<GameFrame>,
    device_rate: u32,
    /// The gain now, and the one it is on its way to (see [`Feeder::set_volume`]).
    volume: f32,
    wanted_volume: f32,
    /// False while (re)filling the queue after start or a gap.
    playing: bool,
    /// Queue length, smoothed over about half a second.
    average: f64,
    /// The lean on top of the normal one that catches up with sound that piled up.
    catch_up: f64,
    /// Frames of fade-out left after a gap, and the level they fade from.
    fade: (usize, GameFrame),
    /// The last frame of the game's sound handed to the device.
    last: GameFrame,
    /// Times the input ran dry while playing.
    pub gaps: usize,
    /// What the device asks for at once, in the game's frames: the most of late, falling back
    /// to what it asks for now (see [`ASKED_MARGIN`], [`ASKED_FORGET`], [`ASKED_MOST`]).
    asked: f64,
    /// The sounds playing over the game's, and their gain before the volume.
    one_shots: OneShots,
    effects: f32,
    /// How much of the game's sound is let through now, 0 to 1, and what that is on its way
    /// to (see [`Feeder::set_hushed`]).
    heard: f32,
    hushed: bool,
}

/// Frames over which the sound fades out when the input runs dry.
const FADE: usize = 64;
/// The queue keeps at least what the device asks for at once, a block (it swings by about that
/// as blocks come in) and this many seconds more. On Linux SDL asks for 1024 frames at a time
/// (23 ms at 44.1 kHz, 743 of the game's): with the queue's own target, 1240, its low point as
/// the blocks came fell to 650 to 720 every few seconds, and each was a gap (Ally X, PipeWire).
/// Where the device asks for 10 ms (WASAPI), the queue's own target is the larger.
const ASKED_MARGIN: f64 = 0.010;
/// Seconds over which a large request is forgotten, falling back to what the device asks for
/// now (by e, so some 2% is left after four times this): WASAPI asks for the whole of its buffer
/// once after its thread was held up, which must not keep the sound later from then on.
const ASKED_FORGET: f64 = 2.0;
/// Seconds of the device's request the queue keeps at the most: a request larger than that,
/// once or always, is not answered with a queue as long and the delay it makes.
const ASKED_MOST: f64 = 0.100;
/// How much of each back channel goes into the front one on its side, for a device without
/// rear speakers: half the power, so that a sound behind is heard, from a little further off.
const FOLD: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// The front samples with the back ones beside them folded in as [`Output`] folds them for a
/// stereo device (for a stereo file of the sound, say), held at the ends of the range.
pub fn fold_rear(front: &[[i16; 2]], rear: &[[i16; 2]]) -> Vec<[i16; 2]> {
    let back = rear.iter().copied().chain(std::iter::repeat([0, 0]));
    front
        .iter()
        .zip(back)
        .map(|(f, b)| std::array::from_fn(|ch| (f[ch] as f32 + FOLD * b[ch] as f32).round().clamp(-32768.0, 32767.0) as i16))
        .collect()
}
/// Most the playback speed leans to follow the queue.
const MAX_LEAN: f64 = 0.005;
/// Most the playback speed leans more, to play out sound that waited while the device was
/// away: an eighth (12.6 % when the lean for the queue's own length is added, two semitones),
/// for about ten seconds for each second the device was away (3 s for 0.3 s, 9 s for 0.9 s).
const MAX_CATCH_UP: f64 = 0.12;
/// How much the lean grows for each target's worth of sound waiting beyond [`CATCH_UP_FROM`].
const CATCH_UP_PER_TARGET: f64 = 0.04;
/// Waiting sound counts as piled up (to be caught up with) beyond this many seconds more than
/// the queue's target. The queue swings by a block or so in normal play, which is not it.
const CATCH_UP_FROM: f64 = 0.030;
/// How much of the way to the lean wanted it moves in each fill (about 10 ms apart): its pace is
/// that of the queue's length over some 200 ms, not of each block that comes in.
const CATCH_UP_SMOOTH: f64 = 0.05;
/// A frame is silent when all its channels are within two steps of a 16-bit sample of nothing;
/// a stretch of silence is cut only if it is at least `CUT_MIN` frames long, and then shortened
/// to `CUT_KEEP` (about 3 ms and 1.5 ms at the console's rate).
const SILENT: f32 = 2.0 / 32768.0;
const CUT_MIN: usize = 96;
const CUT_KEEP: usize = 48;
/// Most the gain moves in one frame towards a new volume: the whole way in about 10 ms, so a
/// volume slider being moved makes no clicks.
const VOLUME_STEP: f32 = 1.0 / 512.0;
/// How long the game's sound takes to fade out when it is hushed, and back in, in seconds:
/// less than is queued when the game is held still (see [`Queue::target`]), so the fade is
/// over before the queue runs dry.
const HUSH_SECONDS: f32 = 0.025;

impl Feeder {
    pub fn new(device_rate: u32, volume: f32) -> Feeder {
        Feeder {
            resampler: Resampler::default(),
            game: Vec::new(),
            device_rate,
            volume,
            wanted_volume: volume,
            playing: false,
            average: 0.0,
            catch_up: 0.0,
            fade: (0, [0.0; 4]),
            last: [0.0; 4],
            gaps: 0,
            asked: 0.0,
            one_shots: OneShots::default(),
            effects: 1.0,
            heard: 1.0,
            hushed: false,
        }
    }

    /// Fades the game's sound out (the sounds played over it go on), or back in.
    pub fn set_hushed(&mut self, hushed: bool) {
        self.hushed = hushed;
        // Nothing of the game's is heard yet (a new stream, on a device the sound has just moved
        // to): there is nothing to fade out, and it would begin with a moment of a muted game.
        if hushed && !self.playing {
            self.heard = 0.0;
        }
    }

    /// Changes the gain (0 to 1), smoothly, from the next frame filled.
    pub fn set_volume(&mut self, volume: f32) {
        self.wanted_volume = volume;
    }

    /// Changes the gain (0 to 1) of the sounds played over the game's, before the volume.
    pub fn set_effects_volume(&mut self, effects: f32) {
        self.effects = effects;
    }

    /// Starts a sound over the game's, from the next frame filled.
    pub fn play(&mut self, sound: OneShot) {
        self.one_shots.start(sound);
    }

    /// Fills `out` for a stereo device: the game's sound from `queue`, its back channels folded
    /// into the front (where it has any), then the sounds played over it, at the effects volume
    /// times the volume wanted.
    pub fn fill(&mut self, queue: &mut Queue, out: &mut [Frame]) {
        let mut game = std::mem::take(&mut self.game);
        game.resize(out.len(), [0.0; 4]);
        self.fill_game(queue, &mut game);
        for (o, g) in out.iter_mut().zip(&game) {
            *o = [g[0] + FOLD * g[2], g[1] + FOLD * g[3]];
        }
        self.game = game;
        self.one_shots.mix(out, self.device_rate, self.effects * self.wanted_volume);
    }

    /// Fills `out` and `rear` for a device with rear speakers: the game's front channels and,
    /// beside them, its back ones; the sounds played over it go to the front.
    pub fn fill_with_rear(&mut self, queue: &mut Queue, out: &mut [Frame], rear: &mut [Frame]) {
        let mut game = std::mem::take(&mut self.game);
        game.resize(out.len(), [0.0; 4]);
        self.fill_game(queue, &mut game);
        for ((o, r), g) in out.iter_mut().zip(rear.iter_mut()).zip(&game) {
            *o = [g[0], g[1]];
            *r = [g[2], g[3]];
        }
        self.game = game;
        self.one_shots.mix(out, self.device_rate, self.effects * self.wanted_volume);
    }

    fn fill_game(&mut self, queue: &mut Queue, out: &mut [GameFrame]) {
        // (What the device takes at once, in the game's frames: the most of late, see `asked`.)
        if self.device_rate > 0 {
            let now = out.len() as f64 * queue.rate as f64 / self.device_rate as f64;
            let forget = (-(out.len() as f64 / self.device_rate as f64) / ASKED_FORGET).exp();
            self.asked = (now + (self.asked - now).max(0.0) * forget).min(queue.rate as f64 * ASKED_MOST);
        }
        let target = queue.target().max(self.asked + queue.block as f64 + queue.rate as f64 * ASKED_MARGIN);
        let queued = queue.frames.len() as f64;
        if queue.rate == 0 || (!self.playing && queued < target) {
            self.fade_out(out);
            self.last = out.last().copied().unwrap_or(self.last);
            return;
        }
        if !self.playing {
            self.playing = true;
            self.average = queued;
            self.catch_up = 0.0;
            self.resampler.reset();
        }
        // Sound that piled up while the device was away is caught up with, not thrown away:
        // its silence is cut out, and what is left is played a little faster.
        let piled_from = target + queue.rate as f64 * CATCH_UP_FROM;
        if queued > piled_from + target {
            let cut = queue.cut_silence((queued - piled_from) as usize);
            self.average = (self.average - cut as f64).max(target);
        }
        let waiting = queue.frames.len() as f64;
        self.average += (waiting - self.average) * 0.02;
        // The queue swings by a block as blocks come in, which must not be heard as the pitch
        // swinging with it: the lean to catch up with follows it slowly.
        let wanted = ((waiting - piled_from) / target * CATCH_UP_PER_TARGET).clamp(0.0, MAX_CATCH_UP);
        self.catch_up += (wanted - self.catch_up) * CATCH_UP_SMOOTH;
        let lean = ((self.average - target) / target).clamp(-1.0, 1.0) * MAX_LEAN + self.catch_up;
        let step = queue.rate as f64 / self.device_rate as f64 * (1.0 + lean);
        let written = self.resampler.process(step, &mut || queue.frames.pop_front(), out);
        let hush_step = 1.0 / (self.device_rate as f32 * HUSH_SECONDS).max(1.0);
        let heard_wanted = if self.hushed { 0.0 } else { 1.0 };
        for frame in &mut out[..written] {
            if self.volume != self.wanted_volume {
                self.volume += (self.wanted_volume - self.volume).clamp(-VOLUME_STEP, VOLUME_STEP);
            }
            if self.heard != heard_wanted {
                self.heard += (heard_wanted - self.heard).clamp(-hush_step, hush_step);
            }
            let gain = self.volume * self.heard;
            *frame = frame.map(|v| v * gain);
        }
        if written < out.len() {
            self.playing = false;
            // Hushed, the game may well be held still: its sound stopping is no fault then.
            if !self.hushed {
                self.gaps += 1;
            }
            // What comes after a hush starts from nothing, however far the fade had come.
            if self.hushed {
                self.heard = 0.0;
            }
            self.fade = (FADE, if written > 0 { out[written - 1] } else { self.last });
            self.fade_out(&mut out[written..]);
        }
        self.last = out.last().copied().unwrap_or(self.last);
    }

    fn fade_out(&mut self, out: &mut [GameFrame]) {
        for frame in out.iter_mut() {
            let (left, from) = self.fade;
            if left == 0 {
                *frame = [0.0; 4];
                continue;
            }
            let gain = (left - 1) as f32 / FADE as f32;
            *frame = from.map(|v| v * gain);
            self.fade.0 -= 1;
        }
    }
}

pub(crate) struct Shared {
    pub queue: Mutex<Queue>,
    /// What the game sends to each Wii Remote's speaker, the first player's and the second's
    /// (see [`Output::push_speaker`]).
    pub speakers: [Mutex<Speaker>; REMOTES],
    pub stop: AtomicBool,
    /// The gain wanted now, as an `f32`'s bits (see [`Output::set_volume`]).
    pub volume: AtomicU32,
    /// The same for the sounds played over the game's (see [`Output::set_effects_volume`]).
    pub effects: AtomicU32,
    /// Sounds asked for and not yet taken by the audio thread.
    pub sounds: Mutex<Vec<OneShot>>,
    /// The name of the device playing now.
    pub device: Mutex<String>,
    /// The game's sound is hushed (see [`Output::hush`]).
    pub hushed: AtomicBool,
    /// The game is fast-forwarded (see [`Output::set_speed`]).
    pub fast: AtomicBool,
}

impl Shared {
    /// Drops everything waiting to be played: the game's sound, the remote's and the sounds over them.
    pub fn drop_waiting(&self) {
        self.queue.lock().unwrap().frames.clear();
        self.drop_stale();
    }

    /// Drops the sounds that would come late: the remote's and the ones played over the game's.
    /// The game's own sound waits (up to a second of it): it is caught up with, not lost.
    pub fn drop_stale(&self) {
        self.sounds.lock().unwrap().clear();
        self.speakers.iter().for_each(|speaker| speaker.lock().unwrap().clear());
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    pub fn effects(&self) -> f32 {
        f32::from_bits(self.effects.load(Ordering::Relaxed))
    }

    /// Hands the feeder the gains wanted now and the sounds asked for since the last call.
    pub fn brief(&self, feeder: &mut Feeder) {
        feeder.set_volume(self.volume());
        feeder.set_effects_volume(self.effects());
        feeder.set_hushed(self.hushed.load(Ordering::Relaxed));
        for sound in self.sounds.lock().unwrap().drain(..) {
            feeder.play(sound);
        }
    }
}

/// A gain as it is kept: 0 to 1, full for a value that is no number.
fn gain(volume: f32) -> f32 {
    if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 1.0 }
}

/// An open sound output. Dropping it stops the sound.
pub struct Output {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Output {
    /// Opens the device named in `settings` (or the default one) on a new thread.
    pub fn open(settings: &Settings) -> Result<Output, String> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            speakers: std::array::from_fn(|_| Mutex::new(Speaker::default())),
            stop: AtomicBool::new(false),
            volume: AtomicU32::new(gain(settings.volume).to_bits()),
            effects: AtomicU32::new(gain(settings.effects).to_bits()),
            sounds: Mutex::new(Vec::new()),
            device: Mutex::new(String::new()),
            hushed: AtomicBool::new(false),
            fast: AtomicBool::new(false),
        });
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let thread_shared = shared.clone();
        let settings = settings.clone();
        let thread = std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || backend::run(thread_shared, settings, ready_tx))
            .map_err(|e| format!("could not start the audio thread: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(_)) => Ok(Output { shared, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err("the audio thread ended while opening the device".into()),
        }
    }

    /// How many frames of the game's sound are queued, not yet taken by the device.
    pub fn queued(&self) -> usize {
        self.shared.queue.lock().unwrap().frames.len()
    }

    /// The name of the device it plays on now: another one's when the sound has moved (the
    /// system's default changed, say).
    pub fn device(&self) -> String {
        self.shared.device.lock().unwrap().clone()
    }

    /// Changes the gain (0 to 1) while it plays.
    pub fn set_volume(&self, volume: f32) {
        self.shared.volume.store(gain(volume).to_bits(), Ordering::Relaxed);
    }

    /// Changes the gain (0 to 1) of the sounds played over the game's, before the volume.
    pub fn set_effects_volume(&self, effects: f32) {
        self.shared.effects.store(gain(effects).to_bits(), Ordering::Relaxed);
    }

    /// Fades the game's own sound and the remote's out within a few hundredths of a second,
    /// or back in; the sounds played over them ([`Output::play`]) are heard all the while.
    pub fn hush(&self, hushed: bool) {
        self.shared.hushed.store(hushed, Ordering::Relaxed);
    }

    /// The game is fast-forwarded to `speed` times its own speed (1: not): of the sound it
    /// then makes, as much is played as the time that passes takes, at its own pitch. The
    /// remote's speaker is silent meanwhile.
    pub fn set_speed(&self, speed: u32) {
        self.shared.queue.lock().unwrap().set_speed(speed);
        self.shared.fast.store(speed > 1, Ordering::Relaxed);
        if speed > 1 {
            self.shared.speakers.iter().for_each(|speaker| speaker.lock().unwrap().clear());
        }
    }

    /// Plays a sound once over the game's, at its level times the effects volume and the
    /// volume. Too many at once are dropped.
    pub fn play(&self, sound: OneShot) {
        let mut sounds = self.shared.sounds.lock().unwrap();
        if sounds.len() < MAX_VOICES {
            sounds.push(sound);
        }
    }

    /// Queues stereo samples (left, right) at `rate` frames per second.
    pub fn push(&self, samples: &[[i16; 2]], rate: u32) {
        self.shared.queue.lock().unwrap().push(samples, rate);
    }

    /// Queues stereo samples with the back channels (left, right) beside them, the console's
    /// surround: for the device's rear speakers, or folded into the front where it has none.
    pub fn push_with_rear(&self, samples: &[[i16; 2]], rear: &[[i16; 2]], rate: u32) {
        self.shared.queue.lock().unwrap().push_with_rear(samples, rear, rate);
    }

    /// Queues what the game sends to the speaker of Wii Remote `remote` (0 the first player's,
    /// 1 the second's): mono samples at `rate` a second, each times `gain` (the remote's own
    /// volume). They are played centred, along with the game's sound and the other remote's,
    /// at the effects volume times the volume. Each remote has a queue of its own, so that two
    /// remotes' sounds at once are heard together, not one after the other.
    pub fn push_speaker(&self, remote: usize, samples: &[i16], rate: u32, gain: f32) {
        // Fast-forwarded, its little sounds would come in a rush: left out.
        if let Some(speaker) = self.shared.speakers.get(remote).filter(|_| !self.shared.fast.load(Ordering::Relaxed)) {
            speaker.lock().unwrap().push(samples, rate, gain);
        }
    }

    /// How many of remote `remote`'s samples are queued, not yet played.
    pub fn speaker_backlog(&self, remote: usize) -> usize {
        self.shared.speakers.get(remote).map_or(0, |speaker| speaker.lock().unwrap().backlog())
    }

    /// Stops remote `remote`'s sound (its speaker was switched off or muted); what had already
    /// been taken in plays out, a few milliseconds of it.
    pub fn clear_speaker(&self, remote: usize) {
        if let Some(speaker) = self.shared.speakers.get(remote) {
            speaker.lock().unwrap().clear();
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The names of the sound output devices there are now, as the launcher lists them (and as
/// [`Settings::device`] names one).
pub fn devices() -> Vec<String> {
    backend::devices()
}

#[cfg(windows)]
use crate::wasapi as backend;

#[cfg(target_os = "macos")]
use crate::coreaudio as backend;

#[cfg(not(any(windows, target_os = "macos")))]
use crate::sdl as backend;

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 32_000;
    const BLOCK: usize = 560;
    const DEVICE: u32 = 48_000;
    /// Frames the device takes per wake-up (10 ms).
    const PERIOD: usize = 480;

    fn block(value: i16) -> Vec<[i16; 2]> {
        vec![[value, -value]; BLOCK]
    }

    #[test]
    fn a_silence_is_never_perfect_and_never_heard() {
        let mut awake = Awake::new();
        let mut out = vec![[0.0f32; 2]; 48_000];
        out[20_000] = [0.5, -0.25];
        awake.over(&mut out);
        // Sound is left as it is.
        assert_eq!(out[20_000], [0.5, -0.25]);
        out[20_000] = [0.0; 2];
        // At most a step and a half of a 16-bit sample, with no tone or offset of its own.
        assert!(out.iter().flatten().all(|v| v.abs() <= 1.5 / 32768.0));
        let mean = out.iter().map(|f| f[0]).sum::<f32>() / out.len() as f32;
        assert!(mean.abs() < 0.05 / 32768.0, "{mean}");
        // Turned into 16-bit samples, no millisecond of it is all zeros for long.
        let silent = |f: &[[f32; 2]]| f.iter().flatten().all(|v| (v * 32768.0).round() == 0.0);
        assert!(out.chunks(48).all(|ms| !silent(ms)));
    }

    #[test]
    fn silent_until_the_queue_reaches_its_target() {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 1.0);
        let mut out = vec![[1.0f32; 2]; PERIOD];
        queue.push(&block(1000), RATE);
        // Target: half a block plus 30 ms = 280 + 960 frames.
        assert_eq!(queue.target(), 1240.0);
        feeder.fill(&mut queue, &mut out);
        assert!(out.iter().all(|f| *f == [0.0, 0.0]));
        assert_eq!(queue.frames.len(), BLOCK, "nothing taken while filling");
        queue.push(&block(1000), RATE);
        queue.push(&block(1000), RATE);
        feeder.fill(&mut queue, &mut out);
        let level = 1000.0 / 32768.0;
        assert!(out[10..].iter().all(|f| (f[0] - level).abs() < 1e-6 && (f[1] + level).abs() < 1e-6));
    }

    /// Runs the console and the device side by side for `seconds`, the console's clock
    /// `skew` faster; returns the queue lengths seen as the device wakes up and the number of
    /// gaps.
    fn simulate(skew: f64, seconds: f64) -> (Vec<usize>, usize) {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 1.0);
        let mut out = vec![[0.0f32; 2]; PERIOD];
        let block_time = BLOCK as f64 / RATE as f64 / (1.0 + skew);
        let period_time = PERIOD as f64 / DEVICE as f64;
        let (mut next_block, mut next_period) = (0.0, 0.0);
        let mut lengths = Vec::new();
        let mut gaps = 0;
        let mut was_playing = false;
        while next_period < seconds {
            if next_block <= next_period {
                queue.push(&block(1000), RATE);
                next_block += block_time;
            } else {
                lengths.push(queue.frames.len());
                feeder.fill(&mut queue, &mut out);
                if was_playing && !feeder.playing {
                    gaps += 1;
                }
                was_playing = feeder.playing;
                next_period += period_time;
            }
        }
        (lengths, gaps)
    }

    #[test]
    fn clock_drift_is_absorbed_without_gaps() {
        for skew in [0.002, -0.002, 0.0] {
            let (lengths, gaps) = simulate(skew, 120.0);
            assert_eq!(gaps, 0, "skew {skew}");
            // After settling the queue holds steady instead of growing or draining by 0.2 % of
            // 32000 frames a second (3840 frames a minute). Leaning in proportion to the error,
            // it settles 0.2 / 0.5 of the target (496 frames) away from it.
            let mean = |part: &[usize]| part.iter().sum::<usize>() as f64 / part.len() as f64;
            let quarter = lengths.len() / 4;
            let (third, fourth) = (mean(&lengths[2 * quarter..3 * quarter]), mean(&lengths[3 * quarter..]));
            assert!((fourth - third).abs() < 50.0, "skew {skew}: queue moved from {third} to {fourth}");
            let expected = 1240.0 * (1.0 + skew / MAX_LEAN);
            assert!((fourth - expected).abs() < 100.0, "skew {skew}: queue {fourth}, expected {expected}");
            assert!(lengths[2 * quarter..].iter().all(|&l| l < 2500), "skew {skew}");
        }
    }

    #[test]
    fn a_device_that_asks_for_much_at_once_is_kept_fed() {
        // As SDL on PipeWire: 1024 frames at a time at 44.1 kHz, while the game's blocks of 560
        // come at 32 kHz; the two beat, and the queue's low point comes round every few seconds.
        let (device, period) = (44_100u32, 1024usize);
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(device, 1.0);
        let mut out = vec![[0.0f32; 2]; period];
        let block_time = BLOCK as f64 / RATE as f64;
        let period_time = period as f64 / device as f64;
        let (mut next_block, mut next_period) = (0.0, 0.0);
        let (mut gaps, mut was_playing, mut lowest) = (0, false, usize::MAX);
        while next_period < 120.0 {
            if next_block <= next_period {
                queue.push(&block(1000), RATE);
                next_block += block_time;
            } else {
                if next_period > 5.0 {
                    lowest = lowest.min(queue.frames.len());
                }
                feeder.fill(&mut queue, &mut out);
                gaps += usize::from(was_playing && !feeder.playing);
                was_playing = feeder.playing;
                next_period += period_time;
            }
        }
        assert_eq!(gaps, 0);
        // A request is 743 of the game's frames: some 10 ms (320) to spare at the least.
        assert!(lowest >= 743 + 250, "lowest {lowest}");
    }

    #[test]
    fn a_large_request_is_forgotten_and_kept_within_bounds() {
        // As WASAPI at 48 kHz: 10 ms at a time, then once a whole second (its thread held up).
        let mut queue = Queue::default();
        queue.push(&block(1000), RATE);
        let mut feeder = Feeder::new(48_000, 1.0);
        let mut ask = |feeder: &mut Feeder, frames: usize| feeder.fill(&mut queue, &mut vec![[0.0f32; 2]; frames]);
        ask(&mut feeder, 480);
        let usual = feeder.asked;
        assert!((usual - 320.0).abs() < 1e-6, "10 ms is 320 of the game's frames: {usual}");
        ask(&mut feeder, 48_000);
        assert!((feeder.asked - RATE as f64 * ASKED_MOST).abs() < 1e-6, "kept to {ASKED_MOST} s: {}", feeder.asked);
        // Four times `ASKED_FORGET` later, some 2% of the difference is left.
        for _ in 0..800 {
            ask(&mut feeder, 480);
        }
        assert!(feeder.asked - usual < 0.03 * (RATE as f64 * ASKED_MOST - usual), "{}", feeder.asked);
        // A device that always asks for much is answered all along (SDL on PipeWire).
        let mut feeder = Feeder::new(44_100, 1.0);
        for _ in 0..1000 {
            feeder.fill(&mut queue, &mut vec![[0.0f32; 2]; 1024]);
            assert!((feeder.asked - 1024.0 * RATE as f64 / 44_100.0).abs() < 1e-6);
        }
    }

    #[test]
    fn a_stall_fades_out_then_resumes_after_refilling() {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 1.0);
        let mut out = vec![[0.0f32; 2]; PERIOD];
        for _ in 0..3 {
            queue.push(&block(16384), RATE);
        }
        feeder.fill(&mut queue, &mut out);
        assert!(feeder.playing);
        // The game stops delivering: the queue runs out mid-buffer.
        let mut faded = false;
        for _ in 0..10 {
            feeder.fill(&mut queue, &mut out);
            if !feeder.playing {
                faded = true;
                break;
            }
        }
        assert!(faded);
        assert_eq!(feeder.gaps, 1);
        let tail: Vec<f32> = out.iter().map(|f| f[0]).filter(|&s| s != 0.5).collect();
        assert!(tail.windows(2).all(|w| w[1] <= w[0]), "fades down, no jump: {tail:?}");
        assert_eq!(out[PERIOD - 1], [0.0, 0.0]);
        // One block is not enough to restart; three are.
        queue.push(&block(16384), RATE);
        feeder.fill(&mut queue, &mut out);
        assert!(!feeder.playing);
        queue.push(&block(16384), RATE);
        queue.push(&block(16384), RATE);
        feeder.fill(&mut queue, &mut out);
        assert!(feeder.playing);
    }

    #[test]
    fn input_running_out_between_device_periods_still_fades() {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(RATE, 1.0);
        for _ in 0..3 {
            queue.push(&block(16384), RATE);
        }
        let mut out = vec![[0.0f32; 2]; 100];
        feeder.fill(&mut queue, &mut out);
        queue.frames.clear();
        feeder.fill(&mut queue, &mut out);
        assert_eq!(feeder.gaps, 1);
        assert!((out[0][0] - 0.5 * 63.0 / 64.0).abs() < 1e-6, "fades from the last level: {:?}", out[0]);
        assert_eq!(out[99], [0.0, 0.0]);
    }

    #[test]
    fn volume_scales_the_output() {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(RATE, 0.25);
        for _ in 0..3 {
            queue.push(&block(16384), RATE);
        }
        let mut out = vec![[0.0f32; 2]; 100];
        feeder.fill(&mut queue, &mut out);
        assert!((out[50][0] - 0.125).abs() < 1e-6, "{:?}", out[50]);
    }

    #[test]
    fn a_stereo_file_has_the_back_folded_in_and_held_at_the_ends() {
        let folded = fold_rear(&[[1000, -1000], [32000, -32000], [5, 5]], &[[1000, 0], [10000, -10000]]);
        assert_eq!(folded, [[1707, -1000], [32767, -32768], [5, 5]]);
    }

    /// The console's surround: its back channels go to the rear speakers where the device has
    /// them, and into the front where it has not, at half the power on their own side.
    #[test]
    fn the_back_channels_go_behind_or_into_the_front() {
        let fill = |rear_speakers: bool| {
            let mut queue = Queue::default();
            let mut feeder = Feeder::new(RATE, 1.0);
            for _ in 0..3 {
                queue.push_with_rear(&block(8192), &vec![[16384, 0]; BLOCK], RATE);
            }
            let (mut out, mut rear) = (vec![[0.0f32; 2]; 100], vec![[0.0f32; 2]; 100]);
            match rear_speakers {
                true => feeder.fill_with_rear(&mut queue, &mut out, &mut rear),
                false => feeder.fill(&mut queue, &mut out),
            }
            (out[50], rear[50])
        };
        let (front, rear) = fill(true);
        assert!((front[0] - 0.25).abs() < 1e-6 && (front[1] + 0.25).abs() < 1e-6, "{front:?}");
        assert!((rear[0] - 0.5).abs() < 1e-6 && rear[1].abs() < 1e-6, "{rear:?}");
        let (front, _) = fill(false);
        assert!((front[0] - (0.25 + 0.5 * FOLD)).abs() < 1e-6 && (front[1] + 0.25).abs() < 1e-6, "{front:?}");
        // Without back channels, the front is as it was.
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(RATE, 1.0);
        for _ in 0..3 {
            queue.push(&block(8192), RATE);
        }
        let mut out = vec![[0.0f32; 2]; 100];
        feeder.fill(&mut queue, &mut out);
        assert!((out[50][0] - 0.25).abs() < 1e-6, "{:?}", out[50]);
    }

    #[test]
    fn devices_are_listed_once_each() {
        let names = devices();
        for (i, name) in names.iter().enumerate() {
            assert!(!name.is_empty());
            assert!(!names[..i].contains(name), "{name} twice");
        }
    }

    /// Opens the default device and plays silence on it for a moment.
    #[test]
    #[ignore = "opens the sound device"]
    fn an_open_output_takes_a_new_volume_and_gives_way_to_another() {
        let settings = Settings { volume: 0.5, effects: 0.5, device: String::new(), rear: false };
        let Ok(first) = Output::open(&settings) else { return };
        first.set_volume(0.1);
        assert_eq!(first.shared.volume(), 0.1);
        first.set_volume(f32::NAN);
        assert_eq!(first.shared.volume(), 1.0);
        assert_eq!(first.shared.effects(), 0.5);
        first.set_effects_volume(7.0);
        assert_eq!(first.shared.effects(), 1.0);
        // A sound of silence is taken by the audio thread and played out.
        first.set_volume(0.0);
        first.play(OneShot { samples: vec![0.0; 320].into(), rate: 32_000.0, level: 1.0, fader: None });
        std::thread::sleep(std::time::Duration::from_millis(100));
        // Another is opened (on a device by name, when there is one) before the first stops.
        assert!(first.shared.sounds.lock().unwrap().is_empty(), "the audio thread took the sound");
        let named = Settings { volume: 0.2, effects: 1.0, device: devices().into_iter().next().unwrap_or_default(), rear: false };
        let second = Output::open(&named).expect("a second stream opens beside the first");
        assert!(named.device.is_empty() || second.device() == named.device);
        drop(first);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    #[test]
    fn a_new_volume_is_reached_smoothly() {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(RATE, 1.0);
        for _ in 0..6 {
            queue.push(&block(16384), RATE);
        }
        let mut out = vec![[0.0f32; 2]; 100];
        feeder.fill(&mut queue, &mut out);
        assert!((out[50][0] - 0.5).abs() < 1e-6, "{:?}", out[50]);
        feeder.set_volume(0.0);
        let mut out = vec![[0.0f32; 2]; 1024];
        feeder.fill(&mut queue, &mut out);
        // No step: each frame a little quieter than the one before, silent within 512.
        assert!(out[0][0] > 0.49 && out[0][0] < 0.5, "{:?}", out[0]);
        assert!(out.windows(2).all(|w| w[1][0] <= w[0][0] && w[0][0] - w[1][0] < 0.002));
        assert_eq!(out[600][0], 0.0);
    }

    #[test]
    fn a_new_stream_of_a_hushed_game_begins_silent() {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 1.0);
        feeder.set_hushed(true);
        for _ in 0..40 {
            queue.push(&block(16384), RATE);
        }
        let mut out = vec![[1.0f32; 2]; 3 * PERIOD];
        feeder.fill(&mut queue, &mut out);
        assert!(feeder.playing && out.iter().all(|f| *f == [0.0, 0.0]));
        // Back up from there as ever.
        feeder.set_hushed(false);
        feeder.fill(&mut queue, &mut out);
        assert!(out[0][0].abs() < 0.001 && (out[3 * PERIOD - 1][0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn hushed_the_games_sound_fades_out_and_back_in_while_other_sounds_play_on() {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 1.0);
        let mut out = vec![[0.0f32; 2]; PERIOD];
        for _ in 0..40 {
            queue.push(&block(16384), RATE);
        }
        feeder.fill(&mut queue, &mut out);
        assert!((out[PERIOD - 1][0] - 0.5).abs() < 1e-6);
        // Hushed: down to nothing in 25 ms (1200 frames), a little each frame.
        feeder.set_hushed(true);
        let mut faded = vec![[0.0f32; 2]; 3 * PERIOD];
        feeder.fill(&mut queue, &mut faded);
        assert!(faded[0][0] < 0.5 && faded[0][0] > 0.49, "{:?}", faded[0]);
        assert!(faded.windows(2).all(|w| w[1][0] <= w[0][0] && w[0][0] - w[1][0] < 0.001), "no step on the way down");
        assert!(faded[1100][0] > 0.0 && faded[1210][0] == 0.0, "{:?} {:?}", faded[1100], faded[1210]);
        // A menu sound is heard over the hush, at its own level.
        feeder.play(tick(1.0));
        feeder.fill(&mut queue, &mut out);
        assert!((out[10][0] - 0.5).abs() < 1e-6 && out[200][0] == 0.0, "{:?} {:?}", out[10], out[200]);
        // The game is held still: its sound stops coming, which is no gap in playback.
        queue.frames.clear();
        feeder.fill(&mut queue, &mut out);
        assert!(!feeder.playing);
        assert_eq!(feeder.gaps, 0);
        assert!(out.iter().all(|f| *f == [0.0, 0.0]));
        // Let go and unhushed: silence until the queue has refilled, then up from nothing.
        feeder.set_hushed(false);
        for _ in 0..40 {
            queue.push(&block(16384), RATE);
        }
        let mut back = vec![[0.0f32; 2]; 3 * PERIOD];
        feeder.fill(&mut queue, &mut back);
        assert!(back[0][0].abs() < 0.001, "starts from nothing: {:?}", back[0]);
        assert!(back.windows(2).all(|w| (w[1][0] - w[0][0]).abs() < 0.01), "no step on the way up");
        assert!((back[3 * PERIOD - 1][0] - 0.5).abs() < 1e-6);
    }

    /// Runs the console, at `speed` times its own, and the device side by side for `seconds`;
    /// returns the queue lengths seen as the device wakes up, and the gaps.
    fn simulate_fast(speed: u32, seconds: f64) -> (Vec<usize>, usize) {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 1.0);
        let mut out = vec![[0.0f32; 2]; PERIOD];
        // A second at the game's own speed first, then fast-forward.
        let period_time = PERIOD as f64 / DEVICE as f64;
        let (mut next_block, mut next_period) = (0.0, 0.0);
        let mut lengths = Vec::new();
        while next_period < 1.0 + seconds {
            let fast = next_block >= 1.0;
            if next_block <= next_period {
                queue.set_speed(if fast { speed } else { 1 });
                queue.push(&block(1000), RATE);
                next_block += BLOCK as f64 / RATE as f64 / if fast { speed as f64 } else { 1.0 };
            } else {
                if next_period >= 1.5 {
                    lengths.push(queue.frames.len());
                }
                feeder.fill(&mut queue, &mut out);
                next_period += period_time;
            }
        }
        (lengths, feeder.gaps)
    }

    #[test]
    fn fast_forwarded_the_sound_neither_piles_up_nor_runs_dry() {
        for speed in [2, 3, 4, 8] {
            let (lengths, gaps) = simulate_fast(speed, 30.0);
            assert_eq!(gaps, 0, "speed {speed}");
            let (least, most) = (lengths.iter().min().unwrap(), lengths.iter().max().unwrap());
            // Never empty, and never more than a tenth of a second waiting.
            assert!(*least > 0 && *most < 3200, "speed {speed}: the queue went from {least} to {most}");
        }
    }

    #[test]
    fn started_while_fast_forwarded_the_sound_keeps_some_in_hand() {
        // Fast from the first block (the input held as the game starts, or sound coming back
        // after a hold): playback waits for more than one grain, so the queue does not swing
        // down to nothing before each next one.
        for speed in [2u32, 4, 8] {
            let mut queue = Queue::default();
            let mut feeder = Feeder::new(DEVICE, 1.0);
            let mut out = vec![[0.0f32; 2]; PERIOD];
            queue.set_speed(speed);
            let period_time = PERIOD as f64 / DEVICE as f64;
            let block_time = BLOCK as f64 / RATE as f64 / speed as f64;
            let (mut next_block, mut next_period) = (0.0, 0.0);
            let mut least = usize::MAX;
            while next_period < 20.0 {
                if next_block <= next_period {
                    queue.push(&block(1000), RATE);
                    next_block += block_time;
                } else {
                    if feeder.playing && next_period > 1.0 {
                        least = least.min(queue.frames.len());
                    }
                    feeder.fill(&mut queue, &mut out);
                    next_period += period_time;
                }
            }
            assert_eq!(feeder.gaps, 0, "speed {speed}");
            // A hundredth of a second and more is always waiting.
            assert!(least >= 320, "speed {speed}: the queue went down to {least} frames");
        }
    }

    #[test]
    fn running_dry_while_unhushed_is_still_a_gap() {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 1.0);
        let mut out = vec![[0.0f32; 2]; PERIOD];
        for _ in 0..3 {
            queue.push(&block(16384), RATE);
        }
        for _ in 0..10 {
            feeder.fill(&mut queue, &mut out);
        }
        assert_eq!(feeder.gaps, 1);
    }

    fn tick(level: f32) -> OneShot {
        OneShot { samples: vec![0.5; 64].into(), rate: DEVICE as f32, level, fader: None }
    }

    #[test]
    fn a_sound_plays_over_silence_before_the_game_has_any_sound() {
        // Nothing queued yet (the menu opened while the game was still starting up).
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 1.0);
        feeder.play(tick(0.5));
        let mut out = vec![[1.0f32; 2]; PERIOD];
        feeder.fill(&mut queue, &mut out);
        assert!(out[1..63].iter().all(|f| *f == [0.25, 0.25]), "{:?}", &out[..4]);
        assert!(out[65..].iter().all(|f| *f == [0.0, 0.0]));
        assert!(!feeder.playing);
        assert_eq!(feeder.gaps, 0);
    }

    #[test]
    fn a_sound_is_added_after_the_games_sound_at_effects_times_master() {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 0.5);
        feeder.set_effects_volume(0.5);
        for _ in 0..6 {
            queue.push(&block(16384), RATE);
        }
        let mut out = vec![[0.0f32; 2]; PERIOD];
        feeder.fill(&mut queue, &mut out);
        // The game's sound alone: half scale at half volume.
        assert!((out[100][0] - 0.25).abs() < 1e-6 && (out[100][1] + 0.25).abs() < 1e-6, "{:?}", out[100]);
        feeder.play(tick(0.8));
        feeder.fill(&mut queue, &mut out);
        // 0.5 x level 0.8 x effects 0.5 x master 0.5 on both sides, over the game's.
        assert!((out[10][0] - (0.25 + 0.1)).abs() < 1e-6 && (out[10][1] - (-0.25 + 0.1)).abs() < 1e-6, "{:?}", out[10]);
        assert!((out[100][0] - 0.25).abs() < 1e-6, "the game's sound goes on as it was: {:?}", out[100]);
    }

    #[test]
    fn sounds_played_over_it_leave_the_games_stream_as_it_was() {
        // Two feeders fed the same, one of them playing sounds all the while: the queue is
        // drawn on alike, gaps and all, and the difference in sound is the sounds alone.
        let (mut plain_queue, mut busy_queue) = (Queue::default(), Queue::default());
        let (mut plain, mut busy) = (Feeder::new(DEVICE, 0.7), Feeder::new(DEVICE, 0.7));
        let (mut a, mut b) = (vec![[0.0f32; 2]; PERIOD], vec![[0.0f32; 2]; PERIOD]);
        let mut heard = false;
        for period in 0..400 {
            // Blocks come a little too slowly for a while, so the queue runs dry and refills.
            if period % 2 == 0 && !(100..130).contains(&period) {
                plain_queue.push(&block(8000), RATE);
                busy_queue.push(&block(8000), RATE);
            }
            if period % 7 == 0 {
                busy.play(tick(0.5));
            }
            plain.fill(&mut plain_queue, &mut a);
            busy.fill(&mut busy_queue, &mut b);
            assert_eq!(plain_queue.frames.len(), busy_queue.frames.len(), "period {period}");
            assert_eq!((plain.playing, plain.gaps, plain.last), (busy.playing, busy.gaps, busy.last), "period {period}");
            for (x, y) in a.iter().zip(&b) {
                let added = y[0] - x[0];
                assert!((0.0..0.5 * 0.5 * 0.7 + 1e-5).contains(&added) && (y[1] - x[1] - added).abs() < 1e-6, "period {period}: {x:?} {y:?}");
                heard |= added > 0.1;
            }
        }
        assert!(plain.gaps > 0 && heard);
    }

    /// The game's sound as numbered blocks: `silent_blocks` of silence, then blocks that are each
    /// a level of their own (`FIRST`, one more, ...), made at the console's pace, for a device that wakes
    /// every 10 ms, except between `away.0` and `away.1` seconds, when its thread is not run
    /// (the machine busy, the stream lost and opened again). Returns what the device was given
    /// (with the time it was given at, in seconds) and the queue's length as it woke.
    fn play_while_away(silent_blocks: usize, away: (f64, f64), seconds: f64) -> (Vec<(f64, Frame)>, Vec<(f64, usize)>) {
        let mut queue = Queue::default();
        let mut feeder = Feeder::new(DEVICE, 1.0);
        let block_time = BLOCK as f64 / RATE as f64;
        let period_time = PERIOD as f64 / DEVICE as f64;
        let (mut next_block, mut next_period) = (0.0, 0.0);
        let mut made = 0;
        let (mut heard, mut lengths) = (Vec::new(), Vec::new());
        let mut out = vec![[0.0f32; 2]; PERIOD];
        while next_period < seconds {
            if next_block <= next_period {
                let level = if made < silent_blocks { 0 } else { (made - silent_blocks) as i16 + FIRST };
                queue.push(&block(level), RATE);
                made += 1;
                next_block += block_time;
            } else {
                if !(away.0..away.1).contains(&next_period) {
                    lengths.push((next_period, queue.frames.len()));
                    feeder.fill(&mut queue, &mut out);
                    heard.extend(out.iter().map(|&f| (next_period, f)));
                }
                next_period += period_time;
            }
        }
        (heard, lengths)
    }

    /// The level of the first block of `play_while_away`'s sound: above what counts as silence.
    const FIRST: i16 = 10;

    /// The number of the block a frame of `play_while_away`'s sound is from (0: silence).
    fn block_of(frame: Frame) -> usize {
        ((frame[0] * 32768.0).round() as usize + 1).saturating_sub(FIRST as usize)
    }

    /// How many frames of the device each block of the sound (by number) took.
    fn frames_per_block(heard: &[(f64, Frame)]) -> Vec<usize> {
        let mut counts = Vec::new();
        for &(_, f) in heard {
            let b = block_of(f);
            counts.resize(counts.len().max(b + 1), 0);
            counts[b] += 1;
        }
        counts
    }

    #[test]
    fn a_sound_that_starts_while_the_device_is_away_is_heard_from_its_first_sample() {
        // A second of silence, then the sound, and the device away for half a second from
        // just before the sound's first block to well after it: the queue holds what the game
        // made meanwhile, more than the old rule let it keep (a quarter of a second).
        let silent_blocks = 60;
        let start = silent_blocks as f64 * BLOCK as f64 / RATE as f64;
        let (heard, lengths) = play_while_away(silent_blocks, (start - 0.02, start + 0.5), 12.0);
        let counts = frames_per_block(&heard);
        let frames_of = |n: usize| counts.get(n).copied().unwrap_or(0);
        // Every block of the sound is heard whole, from the first to the last. (A frame or two
        // between the silence and the sound are in between: not counted.)
        let last = (1..2000).take_while(|&n| frames_of(n) > 100).last().unwrap();
        assert!(last > 600, "the sound went on: {last}");
        assert!((1..last).all(|n| frames_of(n) > 700), "a block was lost or cut short");
        // Played faster than it was made while it caught up: a block takes fewer than 840 frames
        // of the device's, which is the 560 of it at the pace it was made at, down to a
        // seventh fewer. Then its own pace again.
        assert!((1..100).any(|n| frames_of(n) < 790), "caught up by playing faster");
        assert!((1..last).all(|n| frames_of(n) >= 745), "by at most an eighth");
        assert!((835..=842).contains(&frames_of(last - 1)), "its own pace again in the end: {} frames", frames_of(last - 1));
        // And back to the normal delay within seconds.
        let target = 1240;
        let late = lengths.iter().filter(|&&(t, _)| t > 9.0).map(|&(_, l)| l);
        assert!(late.max().unwrap() < target + 1400, "the queue is back to its target");
    }

    #[test]
    fn a_device_away_for_long_loses_the_oldest_after_a_second_only() {
        // Away for two seconds: the queue keeps its second, and the sound that starts first in
        // it is the oldest of that second, not of the two.
        let (heard, _) = play_while_away(10, (0.1, 2.1), 14.0);
        // (A frame or two between the silence and the sound are in between: not counted.)
        let counts = frames_per_block(&heard);
        let frames_of = |n: usize| counts.get(n).copied().unwrap_or(0);
        let first = (1..200).find(|&n| frames_of(n) > 100).unwrap();
        let made_by_then = ((2.1 * RATE as f64) / BLOCK as f64) as usize - 10;
        let kept = RATE as usize / BLOCK;
        assert!(first >= made_by_then - kept - 1 && first <= made_by_then - kept + 2, "first heard {first}, made by then {made_by_then}");
    }

    #[test]
    fn waiting_silence_is_cut_and_the_sound_around_it_is_left_alone() {
        let mut queue = Queue::default();
        queue.push(&block(7), RATE);
        queue.push(&vec![[0, 0]; 3000], RATE);
        queue.push(&block(9), RATE);
        queue.push(&vec![[0, 0]; 60], RATE);
        queue.push(&block(11), RATE);
        let total = queue.frames.len();
        // Wanted more than there is to cut: the long stretch goes down to what is kept of it, the
        // short one stays.
        let cut = queue.cut_silence(10_000);
        assert_eq!(cut, 3000 - CUT_KEEP);
        assert_eq!(queue.frames.len(), total - cut);
        let levels: Vec<usize> = queue.frames.iter().map(|f| (f[0] * 32768.0).round() as usize).collect();
        let runs: Vec<(usize, usize)> = levels.iter().fold(Vec::new(), |mut runs, &l| match runs.last_mut() {
            Some((last, n)) if *last == l => {
                *n += 1;
                runs
            }
            _ => {
                runs.push((l, 1));
                runs
            }
        });
        assert_eq!(runs, [(7, BLOCK), (0, CUT_KEEP), (9, BLOCK), (0, 60), (11, BLOCK)]);
        // Only as much as is wanted.
        let mut queue = Queue::default();
        queue.push(&vec![[0, 0]; 3000], RATE);
        assert_eq!(queue.cut_silence(1000), 1000);
        assert_eq!(queue.frames.len(), 2000);
        // Sound that is quiet but not silent is never cut.
        let mut queue = Queue::default();
        queue.push(&vec![[3, 0]; 3000], RATE);
        assert_eq!(queue.cut_silence(1000), 0);
        assert_eq!(queue.frames.len(), 3000);
    }

    #[test]
    fn silence_that_piled_up_is_cut_not_played_faster() {
        // The device away for half a second while the game made only silence: afterwards the
        // queue is back to its target at once, the sound that follows played at its own pitch.
        let (heard, lengths) = play_while_away(100, (0.5, 1.0), 6.0);
        let after = lengths.iter().find(|&&(t, _)| t > 1.05).unwrap().1;
        assert!(after < 1240 + 4000, "{after} frames waiting just after");
        // The sound (blocks of 560 frames at 32 kHz make 840 at 48 kHz) at its own speed.
        let counts = frames_per_block(&heard);
        let frames_of = |n: usize| counts.get(n).copied().unwrap_or(0);
        assert!((834..=842).contains(&frames_of(30)), "{} frames", frames_of(30));
    }

    #[test]
    fn music_is_caught_up_within_a_pitch_and_a_time_that_are_known() {
        // Continuous sound, the device away from the first second for a while: how high the
        // pitch goes and for how long it is more than 2 % up are what a player hears of a
        // stall. They are written down in PLAN.md ("Sound lost while the device is away").
        for (away, longest) in [(0.3, 4.0), (0.6, 7.0), (0.9, 10.0)] {
            let (heard, _) = play_while_away(0, (1.0, 1.0 + away), 30.0);
            let counts = frames_per_block(&heard);
            let last = counts.iter().rposition(|&c| c > 100).unwrap();
            let (mut worst, mut fast_blocks) = (1.0f64, 0);
            // (The first blocks and the last ones are cut by the start and the end of the run.)
            for (n, &c) in counts.iter().enumerate().skip(4).take_while(|&(n, _)| n + 3 <= last) {
                let pitch = 840.0 / c as f64;
                worst = worst.max(pitch);
                if pitch > 1.02 && n > 0 {
                    fast_blocks += 1;
                }
            }
            let seconds_fast = fast_blocks as f64 * BLOCK as f64 / RATE as f64;
            assert!(worst > 1.05 && worst < 1.13, "away {away} s: worst pitch x{worst:.3}");
            assert!(seconds_fast < longest, "away {away} s: more than 2 % up for {seconds_fast:.1} s");
        }
    }

    #[test]
    fn the_queue_holds_at_most_a_second() {
        let mut queue = Queue::default();
        for i in 0..100 {
            queue.push(&block(i), RATE);
        }
        assert_eq!(queue.frames.len(), RATE as usize);
        assert_eq!(queue.frames.back(), Some(&[99.0 / 32768.0, -99.0 / 32768.0, 0.0, 0.0]));
    }
}
