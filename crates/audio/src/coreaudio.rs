//! CoreAudio output through cpal (macOS only).
//!
//! The stream is 32-bit float (16-bit integer where a device takes no float) at the device's
//! own rate, stereo, or with the console's back channels on the rear pair of a device with six
//! channels or more (5.1: front pair, centre, bass, rear pair); it asks for a buffer of 20 ms.
//! If the device goes away (unplugged, its format changed) the thread opens it, or the default
//! device, again. Playing on the default device, it follows macOS' default when that is
//! changed to another, and a device named in the settings that was not there is moved to when
//! it comes. cpal tells of no such changes, so the thread looks every couple of seconds.

use crate::output::{Feeder, Settings, Shared};
use crate::resample::Frame;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, FromSample, SampleFormat, SampleRate, StreamConfig, SupportedBufferSize};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often a playing stream looks whether the sound belongs on another device.
const LOOK_AGAIN: Duration = Duration::from_secs(2);
/// How long a device that was there but did not take the sound is let be before it is tried
/// again.
const REFUSED_FOR: Duration = Duration::from_secs(30);
/// How often a playing stream looks whether it is to stop or has been lost.
const WATCH_EVERY: Duration = Duration::from_millis(50);
/// The stream's buffer, in milliseconds.
const BUFFER_MS: u32 = 20;
/// Frames the callback's scratch space holds from the start: more than any buffer asked for.
/// A larger one the device hands over is met by growing it.
const SCRATCH_FRAMES: usize = 8192;
/// The device channels the rear pair of 5.1 sits on (0 and 1 are the front pair).
const REAR_CHANNELS: [usize; 2] = [4, 5];
/// Channels a device needs for the rear pair to be played apart.
const REAR_NEEDS: u16 = 6;

/// The names of the active output devices, in the system's order, each once.
pub fn devices() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Ok(found) = cpal::default_host().output_devices() {
        for name in found.filter_map(|device| device.name().ok()) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// The device called `wanted`, or the default one for "" or where there is none of that name.
fn choose_device(wanted: &str) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if !wanted.is_empty()
        && let Some(device) = host.output_devices().ok().and_then(|mut found| found.find(|d| d.name().is_ok_and(|n| n == wanted)))
    {
        return Ok(device);
    }
    host.default_output_device().ok_or_else(|| "there is no sound output device".to_string())
}

/// The name of the device the sound belongs on: the one called `wanted` where it is there, else
/// the system's default.
fn current_device(wanted: &str) -> Option<String> {
    choose_device(wanted).ok()?.name().ok()
}

/// What the stream's callback is told of a failure, for the thread that watches it.
type Lost = Arc<Mutex<Option<String>>>;

/// Turns the queue into what the device is handed, in the callback.
struct Renderer {
    shared: Arc<Shared>,
    feeder: Feeder,
    rate: u32,
    channels: usize,
    /// The game's back channels go to `REAR_CHANNELS`.
    rear: bool,
    frames: Vec<Frame>,
    behind: Vec<Frame>,
    /// Keeps the device from a perfect silence (see [`Awake`](crate::output::Awake)).
    awake: crate::output::Awake,
}

impl Renderer {
    fn new(shared: Arc<Shared>, rate: u32, channels: u16, rear: bool) -> Renderer {
        let feeder = Feeder::new(rate, shared.volume());
        let behind = if rear { vec![[0.0; 2]; SCRATCH_FRAMES] } else { Vec::new() };
        let awake = crate::output::Awake::new();
        Renderer { shared, feeder, rate, channels: channels as usize, rear, frames: vec![[0.0; 2]; SCRATCH_FRAMES], behind, awake }
    }

    /// Fills `out`, the device's interleaved samples, with what is due now. Takes no lock but
    /// the queue's and the speakers', and allocates only for a buffer larger than any before.
    fn render<T: cpal::SizedSample + FromSample<f32>>(&mut self, out: &mut [T]) {
        let count = out.len() / self.channels;
        if self.frames.len() < count {
            self.frames.resize(count, [0.0; 2]);
            if self.rear {
                self.behind.resize(count, [0.0; 2]);
            }
        }
        let shared = &*self.shared;
        let gaps = self.feeder.gaps;
        shared.brief(&mut self.feeder);
        match self.rear {
            true => self.feeder.fill_with_rear(&mut shared.queue.lock().unwrap(), &mut self.frames[..count], &mut self.behind[..count]),
            false => self.feeder.fill(&mut shared.queue.lock().unwrap(), &mut self.frames[..count]),
        }
        // Hushed with the game's sound: the remote's fades with its own short ramp.
        let heard = if shared.hushed.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
        for speaker in &shared.speakers {
            speaker.lock().unwrap().mix_into(&mut self.frames[..count], self.rate, shared.effects() * shared.volume() * heard);
        }
        if self.feeder.gaps != gaps {
            eprintln!("[audio] the game's sound arrived late; gap {} in playback", self.feeder.gaps);
        }
        self.awake.over(&mut self.frames[..count]);
        let silence = T::from_sample(0.0);
        out.fill(silence);
        for (i, chunk) in out.chunks_exact_mut(self.channels).enumerate() {
            let [left, right] = self.frames[i];
            if self.channels == 1 {
                // One speaker, or a headset in its call mode: both sides on it.
                chunk[0] = T::from_sample((left + right) * 0.5);
                continue;
            }
            chunk[0] = T::from_sample(left);
            chunk[1] = T::from_sample(right);
            if self.rear {
                chunk[REAR_CHANNELS[0]] = T::from_sample(self.behind[i][0]);
                chunk[REAR_CHANNELS[1]] = T::from_sample(self.behind[i][1]);
            }
        }
    }
}

struct Stream {
    /// Playing while it is held; dropping it stops the sound.
    _stream: cpal::Stream,
    lost: Lost,
    name: String,
    /// For telling when the sound belongs on another device (see [`Stream::belongs_on`]): the
    /// name it was opened for, and a device that turned the sound down, and when.
    wanted: String,
    refused: Option<(String, Instant)>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        // cpal's stream on a device chosen by name holds on to itself (its watch for the device
        // going away has a copy of it), and would play on, silent, until the program ends.
        let _ = self._stream.pause();
    }
}

enum Ended {
    Stopped,
    /// The sound belongs on another device now, of this name.
    Moved(String),
    Lost(String),
}

/// What a stream's start that failed is called.
const STARTING_A_STREAM: &str = "starting a stream";

impl Stream {
    /// Opens the device called `wanted`, or the default one where that is not there or does not
    /// take the sound (which is said unless `quiet`).
    fn open(shared: &Arc<Shared>, wanted: &str, quiet: bool, rear: bool) -> Result<Stream, String> {
        match Stream::open_on(shared, wanted, rear) {
            Err(e) if !wanted.is_empty() => {
                let refused = current_device(wanted).map(|name| (name, Instant::now()));
                let mut stream = Stream::open_on(shared, "", rear)?;
                (stream.wanted, stream.refused) = (wanted.to_string(), refused);
                if !quiet {
                    eprintln!("[audio] {wanted}: {e}; playing on the default device for now");
                }
                Ok(stream)
            }
            opened => opened,
        }
    }

    /// Opens the device called `wanted` (the default one for ""), with the game's back channels
    /// on the rear speakers where `rear` and the device has them; with the sounds behind folded
    /// into the front where the device does not take them apart.
    fn open_on(shared: &Arc<Shared>, wanted: &str, rear: bool) -> Result<Stream, String> {
        match Stream::open_as(shared, wanted, rear) {
            // Only the stream's start, where the format is looked at, is tried again.
            Err(e) if rear && e.starts_with(STARTING_A_STREAM) => {
                eprintln!("[audio] the console's surround: {e} with the rear speakers apart, so they are folded into the front");
                Stream::open_as(shared, wanted, false)
            }
            opened => opened,
        }
    }

    /// `open_on`, asking for the rear speakers apart where `rear`.
    fn open_as(shared: &Arc<Shared>, wanted: &str, rear: bool) -> Result<Stream, String> {
        let device = choose_device(wanted)?;
        let name = device.name().unwrap_or_else(|_| "unnamed device".into());
        let mix = device.default_output_config().map_err(|e| format!("reading the device's format: {e}"))?;
        let device_rate = mix.sample_rate().0;
        let rate = device_rate.max(crate::output::GAME_RATE);
        // As many channels as the device has, no more and no fewer, or it refuses the stream: one
        // (a headset in its call mode), two, or those of all its outputs (an interface), which the
        // format above gives only for the first of them. The front pair, and the rear one where
        // `behind`, are written, and the rest are silent.
        let ranges: Vec<_> = device.supported_output_configs().map_err(|e| format!("reading the device's formats: {e}"))?.collect();
        let channels = ranges.first().map_or(mix.channels(), |range| range.channels()).max(1);
        let behind = rear && channels >= REAR_NEEDS;
        if rear {
            match behind {
                true => eprintln!("[audio] the console's surround: the sounds behind on {name}'s rear speakers"),
                false => eprintln!("[audio] the console's surround: {name} has no rear speakers, so the sounds behind are folded into the front"),
            }
        }
        let takes = |format: SampleFormat| {
            ranges.iter().find(|r| r.channels() == channels && r.sample_format() == format && (r.min_sample_rate().0..=r.max_sample_rate().0).contains(&device_rate))
        };
        let (range, format) = match (takes(SampleFormat::F32), takes(SampleFormat::I16)) {
            (Some(range), _) => (range, SampleFormat::F32),
            (None, Some(range)) => (range, SampleFormat::I16),
            _ => return Err(format!("{STARTING_A_STREAM}: the device takes neither 32-bit float nor 16-bit sound at {device_rate} Hz with {channels} channels")),
        };
        let wanted_frames = device_rate * BUFFER_MS / 1000;
        let buffer_size = match range.buffer_size() {
            SupportedBufferSize::Range { min, max } if min <= max => BufferSize::Fixed(wanted_frames.clamp(*min, *max)),
            _ => BufferSize::Default,
        };
        let config = StreamConfig { channels, sample_rate: SampleRate(rate), buffer_size };
        let lost: Lost = Arc::new(Mutex::new(None));
        let build = |config: &StreamConfig| {
            let mut renderer = Renderer::new(shared.clone(), rate, channels, behind);
            let report = lost.clone();
            let on_error = move |e: cpal::StreamError| *report.lock().unwrap() = Some(e.to_string());
            match format {
                SampleFormat::F32 => device.build_output_stream(config, move |out: &mut [f32], _| renderer.render(out), on_error, None),
                _ => device.build_output_stream(config, move |out: &mut [i16], _| renderer.render(out), on_error, None),
            }
        };
        let stream = match build(&config) {
            Ok(stream) => stream,
            // A fixed buffer the device would not take: its own size will do.
            Err(_) if matches!(config.buffer_size, BufferSize::Fixed(_)) => {
                build(&StreamConfig { buffer_size: BufferSize::Default, ..config })
                    .map_err(|e| format!("{STARTING_A_STREAM}: {e}"))?
            }
            Err(e) => return Err(format!("{STARTING_A_STREAM}: {e}")),
        };
        stream.play().map_err(|e| format!("starting playback: {e}"))?;
        Ok(Stream { _stream: stream, lost, name, wanted: wanted.to_string(), refused: None })
    }

    /// Whether a device turned the sound down a short while ago.
    fn refuses(&self) -> bool {
        self.refused.as_ref().is_some_and(|(_, at)| at.elapsed() < REFUSED_FOR)
    }

    /// The other device `name` says the sound belongs on, if it does.
    fn belongs_on(&self, name: Option<String>) -> Option<String> {
        let let_be = |name: &String| self.refuses() && self.refused.as_ref().is_some_and(|(refused, _)| refused == name);
        name.filter(|name| *name != self.name && !let_be(name))
    }

    /// The device the sound belongs on now, when it is not the one asked for by name (that one
    /// stays where it is until it is lost).
    fn look(&self) -> Option<String> {
        if !self.wanted.is_empty() && self.wanted == self.name {
            return None;
        }
        // While the one asked for is let be, the default one is followed.
        let wanted = if self.refuses() { "" } else { self.wanted.as_str() };
        self.belongs_on(current_device(wanted))
    }

    /// Watches the stream, which the device pulls from, until it is to stop, is lost, or the
    /// sound belongs elsewhere.
    fn watch(&self, shared: &Shared) -> Ended {
        let mut looked = Instant::now();
        loop {
            if shared.stop.load(Ordering::Relaxed) {
                return Ended::Stopped;
            }
            if let Some(e) = self.lost.lock().unwrap().take() {
                return Ended::Lost(e);
            }
            if looked.elapsed() >= LOOK_AGAIN {
                looked = Instant::now();
                if let Some(name) = self.look() {
                    return Ended::Moved(name);
                }
            }
            std::thread::sleep(WATCH_EVERY);
        }
    }
}

/// The audio thread: opens the device, reports the outcome on `ready`, then plays until asked
/// to stop, reopening the device if it is lost.
pub fn run(shared: Arc<Shared>, settings: Settings, ready: Sender<Result<String, String>>) {
    let mut ready = Some(ready);
    // The stream to go on with, when one is open already.
    let mut next: Option<Stream> = None;
    while !shared.stop.load(Ordering::Relaxed) {
        match next.take().map_or_else(|| Stream::open(&shared, &settings.device, false, settings.rear), Ok) {
            Ok(mut stream) => {
                shared.device.lock().unwrap().clone_from(&stream.name);
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Ok(stream.name.clone()));
                }
                match stream.watch(&shared) {
                    Ended::Stopped => break,
                    // The old stream goes once the new one plays: a device that does not take
                    // the sound leaves it where it was.
                    Ended::Moved(name) => match Stream::open(&shared, &settings.device, stream.refused.is_some(), settings.rear) {
                        // It still does not take the sound, and the default one is this one.
                        Ok(new) if new.name == stream.name => {
                            stream.refused = Some((name, Instant::now()));
                            next = Some(stream);
                        }
                        Ok(new) => {
                            eprintln!("[audio] moving from {} to {}", stream.name, new.name);
                            shared.drop_stale();
                            next = Some(new);
                        }
                        Err(e) => {
                            eprintln!("[audio] {e}; staying on {}", stream.name);
                            stream.refused = Some((name, Instant::now()));
                            next = Some(stream);
                        }
                    },
                    Ended::Lost(e) => {
                        eprintln!("[audio] lost {}: {e}; opening it again", stream.name);
                        // The sound the game makes meanwhile waits for the new stream, which
                        // catches up with it; the small sounds that would come late are let go.
                        shared.drop_stale();
                        std::thread::sleep(Duration::from_millis(300));
                    }
                }
            }
            Err(e) => {
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Err(e));
                    break;
                }
                // Keep trying, quietly, until a device comes back.
                shared.drop_waiting();
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
}
