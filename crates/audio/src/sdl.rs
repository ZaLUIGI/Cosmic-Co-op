//! Sound output through SDL 3 (Linux): to PipeWire, PulseAudio or ALSA, whichever SDL finds.
//!
//! The stream is 32-bit float stereo at the device's own rate (four channels, front and back,
//! for the console's surround on a device with rear speakers; SDL places them on the device's
//! own layout). SDL's device thread asks for sound as the device needs it, and is handed what
//! the [`Feeder`] makes of the game's queue, as WASAPI's event is on Windows.
//!
//! Playing on the default device, it follows the system's default (SDL moves the stream when
//! that changes, or when the device goes; it is opened again where the new one has rear
//! speakers and the last did not, or the other way). A device named in the settings that is not
//! there, or does not take the sound, is played on the default one meanwhile, and moved to when
//! it comes (or a while later); one that goes is left for the default.

use crate::output::{Feeder, Settings, Shared};
use crate::resample::Frame;
use sb4_sdl::Playback;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// How often a playing stream looks at which devices there are.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// How long the thread sleeps between looks at whether it is to stop.
const NAP: Duration = Duration::from_millis(50);
/// How long a device that would not take the sound is left before it is tried again (as on
/// Windows).
const REFUSED_FOR: Duration = Duration::from_secs(30);

/// The names of the sound output devices, in SDL's order, each once.
pub fn devices() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (_, name) in sb4_sdl::playback_devices().unwrap_or_default() {
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// What SDL's device thread fills the stream from.
struct Playing {
    shared: Arc<Shared>,
    feeder: Feeder,
    rate: u32,
    rear: bool,
    frames: Vec<Frame>,
    behind: Vec<Frame>,
    /// Keeps the device from a perfect silence (see [`Awake`](crate::output::Awake)).
    awake: crate::output::Awake,
}

impl Playing {
    /// Fills `out` with whole frames of sound: front left and right, and with `rear` the back
    /// two after them.
    fn fill(&mut self, out: &mut [f32]) {
        let channels = if self.rear { 4 } else { 2 };
        let n = out.len() / channels;
        self.frames.resize(n, [0.0; 2]);
        self.behind.resize(n, [0.0; 2]);
        let (frames, behind) = (&mut self.frames[..n], &mut self.behind[..n]);
        let shared = &self.shared;
        let gaps = self.feeder.gaps;
        shared.brief(&mut self.feeder);
        {
            let mut queue = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            match self.rear {
                true => self.feeder.fill_with_rear(&mut queue, frames, behind),
                false => self.feeder.fill(&mut queue, frames),
            }
        }
        // Hushed with the game's sound: the remote's fades with its own short ramp.
        let heard = if shared.hushed.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
        for speaker in &shared.speakers {
            speaker.lock().unwrap_or_else(|e| e.into_inner()).mix_into(frames, self.rate, shared.effects() * shared.volume() * heard);
        }
        if self.feeder.gaps != gaps {
            eprintln!("[audio] the game's sound arrived late; gap {} in playback", self.feeder.gaps);
        }
        self.awake.over(frames);
        match self.rear {
            true => {
                for ((out, f), r) in out.chunks_exact_mut(4).zip(frames.iter()).zip(behind.iter()) {
                    out.copy_from_slice(&[f[0], f[1], r[0], r[1]]);
                }
            }
            false => {
                for (out, f) in out.chunks_exact_mut(2).zip(frames.iter()) {
                    out.copy_from_slice(f);
                }
            }
        }
    }
}

/// An open stream on a device.
struct Stream {
    playback: Playback,
    name: String,
    /// The device opened by its name, and SDL's id for it; none for the system's default.
    device: Option<u32>,
    /// Whether the back channels are apart (four channels).
    rear: bool,
    /// The device the settings name, while the stream is not on it (it is not there, or would
    /// not take the sound).
    wanted: Option<String>,
    /// The id of the device the settings name, which would not take the sound, and when.
    refused: Option<(u32, Instant)>,
}

enum Ended {
    Stopped,
    /// The device the settings name is there (back, or worth trying again): SDL's id for it.
    Moved(u32),
    /// SDL moved the stream to another default device, with or without rear speakers where the
    /// last one was the other way: the stream is to be opened again for its channels.
    Reopen,
    Lost(String),
}

impl Stream {
    /// Opens the device called `wanted`, or the default one where that is not there or does not
    /// take the sound (which is said unless `quiet`).
    fn open(shared: &Arc<Shared>, wanted: &str, rear: bool, quiet: bool) -> Result<Stream, String> {
        let devices = sb4_sdl::playback_devices()?;
        let named = (!wanted.is_empty()).then(|| devices.iter().find(|(_, name)| name == wanted).map(|(id, _)| *id)).flatten();
        let refused = match named {
            Some(id) => match Stream::open_on(shared, id, rear) {
                Ok(stream) => return Ok(stream),
                Err(e) => {
                    if !quiet {
                        eprintln!("[audio] {wanted}: {e}; playing on the default device for now");
                    }
                    Some((id, Instant::now()))
                }
            },
            None => {
                if !wanted.is_empty() && !quiet {
                    eprintln!("[audio] {wanted} is not there; playing on the default device for now");
                }
                None
            }
        };
        let mut stream = Stream::open_on(shared, sb4_sdl::DEFAULT_PLAYBACK, rear)?;
        stream.wanted = (!wanted.is_empty()).then(|| wanted.to_string());
        stream.refused = refused;
        Ok(stream)
    }

    /// Opens device `id` (or the default one) at its own rate, with the game's back channels
    /// apart where `rear` and the device has speakers for them; as two channels, the sounds behind
    /// folded into the front, where it does not take the four.
    fn open_on(shared: &Arc<Shared>, id: u32, rear: bool) -> Result<Stream, String> {
        let (rate, channels) = Playback::format(id)?;
        let rate = rate.max(crate::output::GAME_RATE);
        let name = sb4_sdl::device_name(id);
        let behind = rear && channels >= 4;
        if rear {
            match behind {
                true => eprintln!("[audio] the console's surround: the sounds behind on {name}'s rear speakers"),
                false => eprintln!("[audio] the console's surround: {name} has no rear speakers, so the sounds behind are folded into the front"),
            }
        }
        match Stream::open_as(shared, id, rate, behind) {
            Err(e) if behind => {
                eprintln!("[audio] the console's surround: {e} with the rear speakers apart, so they are folded into the front");
                Stream::open_as(shared, id, rate, false)
            }
            opened => opened,
        }
    }

    /// Opens a stream of `rate` frames a second on `device`, with the back channels apart where
    /// `rear`.
    fn open_as(shared: &Arc<Shared>, device: u32, rate: u32, rear: bool) -> Result<Stream, String> {
        let mut playing = Playing { shared: shared.clone(), feeder: Feeder::new(rate, shared.volume()), rate, rear, frames: Vec::new(), behind: Vec::new(), awake: crate::output::Awake::new() };
        let playback = Playback::open(device, rate, if rear { 4 } else { 2 }, Box::new(move |out| playing.fill(out)))?;
        let mut stream = Stream { playback, name: String::new(), device: (device != sb4_sdl::DEFAULT_PLAYBACK).then_some(device), rear, wanted: None, refused: None };
        stream.name = stream.playing_on();
        Ok(stream)
    }

    /// The name of the device the stream plays on now.
    fn playing_on(&self) -> String {
        let name = self.playback.device_name();
        if name.is_empty() { sb4_sdl::device_name(self.device.unwrap_or(sb4_sdl::DEFAULT_PLAYBACK)) } else { name }
    }

    /// Plays until the thread is to stop, the device goes, or the one asked for comes. `rear`:
    /// whether the settings ask for the console's surround.
    fn play(&mut self, shared: &Shared, rear: bool) -> Ended {
        let mut looked = Instant::now();
        loop {
            if shared.stop.load(Ordering::Relaxed) {
                return Ended::Stopped;
            }
            std::thread::sleep(NAP);
            if looked.elapsed() < LOOK_AGAIN {
                continue;
            }
            looked = Instant::now();
            let devices = sb4_sdl::playback_devices().unwrap_or_default();
            if let Some(id) = self.device
                && !devices.iter().any(|(there, _)| *there == id)
            {
                return Ended::Lost("the device is gone".into());
            }
            // The device asked for is there: come, gone and back (a new id), or a while after it
            // would not take the sound.
            if let Some(wanted) = &self.wanted
                && let Some(&(id, _)) = devices.iter().find(|(_, name)| name == wanted)
                && self.refused.is_none_or(|(refused, at)| refused != id || at.elapsed() >= REFUSED_FOR)
            {
                return Ended::Moved(id);
            }
            // On the default device, SDL has followed the system's to another.
            let name = self.playing_on();
            if !name.is_empty() && name != self.name {
                eprintln!("[audio] moving from {} to {}", self.name, name);
                shared.device.lock().unwrap_or_else(|e| e.into_inner()).clone_from(&name);
                self.name = name;
                if self.device.is_none() && rear && Playback::format(sb4_sdl::DEFAULT_PLAYBACK).is_ok_and(|(_, channels)| (channels >= 4) != self.rear) {
                    return Ended::Reopen;
                }
            }
        }
    }
}

/// The audio thread: opens the device, reports the outcome on `ready`, then plays until asked
/// to stop, opening a device again when it goes.
pub fn run(shared: Arc<Shared>, settings: Settings, ready: Sender<Result<String, String>>) {
    if let Err(e) = sb4_sdl::playback_devices() {
        let _ = ready.send(Err(e));
        return;
    }
    let mut ready = Some(ready);
    // The stream to go on with, when one is open already.
    let mut next: Option<Stream> = None;
    while !shared.stop.load(Ordering::Relaxed) {
        match next.take().map_or_else(|| Stream::open(&shared, &settings.device, settings.rear, false), Ok) {
            Ok(mut stream) => {
                shared.device.lock().unwrap_or_else(|e| e.into_inner()).clone_from(&stream.name);
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Ok(stream.name.clone()));
                }
                match stream.play(&shared, settings.rear) {
                    Ended::Stopped => break,
                    // The old stream goes once the new one plays: a device that does not take the
                    // sound leaves it where it was.
                    Ended::Moved(id) => match Stream::open_on(&shared, id, settings.rear) {
                        Ok(new) => {
                            eprintln!("[audio] {} is there: moving to it", settings.device);
                            drop(stream);
                            shared.drop_stale();
                            next = Some(new);
                        }
                        Err(e) => {
                            if stream.refused.is_none() {
                                eprintln!("[audio] {}: {e}; staying on {}", settings.device, stream.name);
                            }
                            stream.refused = Some((id, Instant::now()));
                            next = Some(stream);
                        }
                    },
                    Ended::Reopen => {
                        drop(stream);
                        shared.drop_stale();
                    }
                    Ended::Lost(e) => {
                        eprintln!("[audio] lost {}: {e}; opening another", stream.name);
                        drop(stream);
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
