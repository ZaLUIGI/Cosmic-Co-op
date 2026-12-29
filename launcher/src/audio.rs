//! Audio output: one stream that mixes the game's looping music with its one-shot menu sounds.
//! A new track fades in while the one before it fades out. Everything played comes from the
//! game files; the launcher has no sound of its own.
//!
//! It plays where the game does, through the same system: cpal on Windows (WASAPI) and macOS
//! (Core Audio), SDL 3 on Linux, so the devices it lists are named as the game names them.

use crate::assets::{Music, Sound};
#[cfg(any(windows, target_os = "macos"))]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// State shared between the interface thread and the audio callback.
struct Shared {
    /// Target gains as `f32` bits.
    music_gain: AtomicU32,
    effects_gain: AtomicU32,
    /// The music to play, and a counter that goes up each time it is replaced.
    music: Mutex<Option<Music>>,
    music_version: AtomicU64,
    /// Output frames the current music has been playing for, and the device's rate.
    music_frames: AtomicU64,
    device_rate: AtomicU32,
}

impl Shared {
    fn new(music_gain: f32) -> Shared {
        Shared {
            music_gain: AtomicU32::new(music_gain.to_bits()),
            effects_gain: AtomicU32::new(1f32.to_bits()),
            music: Mutex::new(None),
            music_version: AtomicU64::new(0),
            music_frames: AtomicU64::new(0),
            device_rate: AtomicU32::new(48_000),
        }
    }
}

/// A track being played: the music and where in it.
struct Playing {
    music: Music,
    /// Position in the music, in its own frames.
    position: f64,
    /// 0 to 1: how far it has faded in (or, for the track being left, how much is left).
    fade: f32,
}

impl Playing {
    /// The next stereo frame, unscaled, and moves on by `step` music frames.
    fn next(&mut self, step: f64) -> (f32, f32) {
        let music = &self.music;
        let frames = music.samples.len() / 2;
        if frames < 2 {
            return (0.0, 0.0);
        }
        let loop_end = music.loop_end.clamp(1, frames);
        let loop_start = music.loop_start.min(loop_end - 1);
        let i = (self.position as usize).min(frames - 1);
        // The frame after the last one before the loop point is the loop's first.
        let j = if i + 1 >= loop_end { loop_start } else { i + 1 };
        let t = (self.position - self.position.floor()) as f32;
        let s = |frame: usize, side: usize| music.samples[frame * 2 + side] as f32;
        let left = s(i, 0) + (s(j, 0) - s(i, 0)) * t;
        let right = s(i, 1) + (s(j, 1) - s(i, 1)) * t;
        self.position += step;
        if self.position >= loop_end as f64 {
            self.position -= (loop_end - loop_start) as f64;
        }
        (left, right)
    }
}

/// A one-shot sound being played.
struct Voice {
    samples: Arc<[f32]>,
    position: f64,
    step: f64,
    gain: f32,
}

/// Most one-shot sounds playing at once; further ones are dropped.
const MAX_VOICES: usize = 12;

/// The mixing state owned by the audio callback.
struct Mixer {
    shared: Arc<Shared>,
    incoming: Receiver<Voice>,
    voices: Vec<Voice>,
    device_rate: u32,
    /// The track playing, and the one before it while it fades out.
    current: Option<Playing>,
    leaving: Option<Playing>,
    music_version: u64,
    music_gain: f32,
    /// How much a fade moves per output frame: in over two seconds, out over one.
    fade_in_step: f32,
    fade_out_step: f32,
    frames_played: u64,
}

impl Mixer {
    fn new(shared: Arc<Shared>, incoming: Receiver<Voice>, device_rate: u32) -> Mixer {
        shared.device_rate.store(device_rate, Ordering::Relaxed);
        Mixer {
            shared,
            incoming,
            voices: Vec::new(),
            device_rate,
            current: None,
            leaving: None,
            music_version: 0,
            music_gain: 0.0,
            fade_in_step: 1.0 / (device_rate as f32 * 2.0),
            fade_out_step: 1.0 / device_rate as f32,
            frames_played: 0,
        }
    }

    /// Fills interleaved output with `channels` channels per frame.
    fn fill(&mut self, out: &mut [f32], channels: usize) {
        // Pick up new music when it has been replaced. Never wait for the interface thread
        // inside the callback: if the lock is busy, try again next time.
        let version = self.shared.music_version.load(Ordering::Acquire);
        if version != self.music_version {
            if let Ok(slot) = self.shared.music.try_lock() {
                // What was playing fades out from wherever it had got to.
                if let Some(old) = self.current.take() {
                    if self.leaving.as_ref().is_none_or(|l| old.fade >= l.fade) {
                        self.leaving = Some(old);
                    }
                }
                self.current = slot.clone().map(|music| Playing {
                    music,
                    position: 0.0,
                    fade: 0.0,
                });
                self.music_version = version;
                self.frames_played = 0;
            }
        }
        while let Ok(voice) = self.incoming.try_recv() {
            if self.voices.len() < MAX_VOICES {
                self.voices.push(voice);
            }
        }
        let music_target = f32::from_bits(self.shared.music_gain.load(Ordering::Relaxed));
        let effects_gain = f32::from_bits(self.shared.effects_gain.load(Ordering::Relaxed));

        for frame in out.chunks_mut(channels.max(1)) {
            // Glide to the target volume so slider moves and muting never click.
            self.music_gain += (music_target - self.music_gain) * 0.002;
            let (mut left, mut right) = (0.0f32, 0.0f32);

            if let Some(playing) = &mut self.current {
                let step = playing.music.rate as f64 / self.device_rate as f64;
                let (l, r) = playing.next(step);
                let gain = self.music_gain * playing.fade / 32768.0;
                left += l * gain;
                right += r * gain;
                playing.fade = (playing.fade + self.fade_in_step).min(1.0);
            }
            if let Some(playing) = &mut self.leaving {
                let step = playing.music.rate as f64 / self.device_rate as f64;
                let (l, r) = playing.next(step);
                let gain = self.music_gain * playing.fade / 32768.0;
                left += l * gain;
                right += r * gain;
                playing.fade -= self.fade_out_step;
                if playing.fade <= 0.0 {
                    self.leaving = None;
                }
            }
            if self.current.is_some() {
                self.frames_played += 1;
            }

            for voice in &mut self.voices {
                let i = voice.position as usize;
                if i + 1 < voice.samples.len() {
                    let t = (voice.position - i as f64) as f32;
                    let s = voice.samples[i] + (voice.samples[i + 1] - voice.samples[i]) * t;
                    left += s * voice.gain * effects_gain;
                    right += s * voice.gain * effects_gain;
                }
                voice.position += voice.step;
            }

            let left = left.clamp(-1.0, 1.0);
            let right = right.clamp(-1.0, 1.0);
            match frame.len() {
                1 => frame[0] = (left + right) * 0.5,
                _ => {
                    frame[0] = left;
                    frame[1] = right;
                    frame[2..].fill(0.0);
                }
            }
        }
        self.voices
            .retain(|v| (v.position as usize) + 1 < v.samples.len());
        self.shared
            .music_frames
            .store(self.frames_played, Ordering::Relaxed);
    }
}

/// Seconds between two looks for a sound device while none is playing, and between two at
/// whether the sound belongs on another one.
const RETRY_SECONDS: f64 = 3.0;

/// The sound devices there are, by name, and the system's default one.
struct Devices {
    default: Option<String>,
    all: Vec<String>,
}

/// A stream playing on a device, and a device to open one on.
#[cfg(any(windows, target_os = "macos"))]
struct Output {
    _stream: cpal::Stream,
}

#[cfg(target_os = "macos")]
impl Drop for Output {
    fn drop(&mut self) {
        // cpal's stream on a device chosen by name holds on to itself (its watch for the device
        // going away has a copy of it): the music would play on there as well as on the next one.
        let _ = self._stream.pause();
    }
}

#[cfg(any(windows, target_os = "macos"))]
type Device = cpal::Device;
#[cfg(not(any(windows, target_os = "macos")))]
type Output = sb4_sdl::Playback;
/// Linux: SDL's id for a device.
#[cfg(not(any(windows, target_os = "macos")))]
type Device = u32;

/// The launcher's audio output.
pub struct Audio {
    shared: Arc<Shared>,
    /// Kept alive for as long as sound should play. `None` when no device could be opened.
    stream: Option<Output>,
    voices: Option<Sender<Voice>>,
    device_rate: u32,
    /// The device name asked for; empty means the system default.
    requested: String,
    /// The open stream's device has gone (unplugged, switched off): set by its own thread.
    gone: Arc<AtomicBool>,
    /// When a device was last looked for again because none is playing.
    retried: f64,
    /// The name of the device in use, and whether the one asked for is there but would not take
    /// the sound.
    playing: String,
    refused: bool,
    /// A device the sound was to move to that did not take it.
    turned_down: Option<String>,
    /// A look at which devices there are, on a thread, and when the last was begun.
    look: Option<Receiver<Devices>>,
    looked: f64,
    /// The device actually in use, or why there is none.
    pub status: String,
    silent: bool,
}

impl Audio {
    /// Opens `device_name` (empty for the system default). With `silent`, no device is opened
    /// at all, for screenshots and tests.
    pub fn new(device_name: &str, silent: bool) -> Audio {
        let mut audio = Audio {
            shared: Arc::new(Shared::new(0.0)),
            stream: None,
            voices: None,
            device_rate: 48_000,
            requested: device_name.to_string(),
            gone: Arc::default(),
            retried: 0.0,
            playing: String::new(),
            refused: false,
            turned_down: None,
            look: None,
            looked: 0.0,
            status: "Audio is off".into(),
            silent,
        };
        if !silent {
            audio.open();
        }
        audio
    }

    /// Names of the output devices, in the order the system lists them.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn output_devices() -> Vec<String> {
        let mut names = Vec::new();
        if let Ok(devices) = cpal::default_host().output_devices() {
            for device in devices {
                if let Ok(name) = device.name() {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
        }
        names
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn output_devices() -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for (_, name) in sb4_sdl::playback_devices().unwrap_or_default() {
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// The device called `name`, if it is there.
    #[cfg(any(windows, target_os = "macos"))]
    fn device_named(name: &str) -> Option<Device> {
        // (By name first: cpal's list of the output devices alone tries every format on each device
        // on the way, a third of a second to a second in all, while the window waits. A headset's
        // microphone can have the same name, and has no format to play in.)
        cpal::default_host().devices().ok()?.find(|d| d.name().is_ok_and(|n| n == name) && d.supported_output_configs().is_ok_and(|mut formats| formats.next().is_some()))
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn device_named(name: &str) -> Option<Device> {
        sb4_sdl::playback_devices().ok()?.into_iter().find(|(_, there)| there == name).map(|(id, _)| id)
    }

    /// The system's default device, and its name.
    #[cfg(any(windows, target_os = "macos"))]
    fn default_device() -> Option<(Device, Option<String>)> {
        cpal::default_host().default_output_device().map(|d| {
            let name = d.name().ok();
            (d, name)
        })
    }

    /// (SDL plays on the default device as it changes.)
    #[cfg(not(any(windows, target_os = "macos")))]
    fn default_device() -> Option<(Device, Option<String>)> {
        let name = sb4_sdl::playback_devices().ok().map(|_| sb4_sdl::device_name(sb4_sdl::DEFAULT_PLAYBACK));
        name.map(|name| (sb4_sdl::DEFAULT_PLAYBACK, Some(name).filter(|n| !n.is_empty())))
    }

    pub fn requested_device(&self) -> &str {
        &self.requested
    }

    /// Switches to another output device (empty for the system default).
    pub fn set_device(&mut self, device_name: &str) {
        if self.requested == device_name {
            return;
        }
        self.requested = device_name.to_string();
        self.refused = false;
        self.turned_down = None;
        // (One under way was begun for the device before.)
        self.look = None;
        if !self.silent {
            self.open();
        }
    }

    /// Goes on with the sound when the device it played on has gone, or when there was none: on
    /// the device asked for if it is back, else on the system's. Looks every few seconds.
    pub fn keep_playing(&mut self, now: f64) {
        if self.gone.load(Ordering::Relaxed) && self.stream.is_some() {
            self.stream = None;
            self.voices = None;
            self.status = "The sound device was taken out".into();
        }
        if self.silent {
            return;
        }
        if self.stream.is_some() {
            self.follow(now);
        } else if (now - self.retried).abs() >= RETRY_SECONDS {
            self.retried = now;
            self.open();
        }
    }

    /// Moves the sound when it belongs on another device than it plays on: the one asked for is
    /// back, or another was made the system's default.
    fn follow(&mut self, now: f64) {
        // (SDL says nothing when the device a stream plays on goes, so on Linux the devices are
        // always looked at.)
        if cfg!(any(windows, target_os = "macos")) && !self.requested.is_empty() && self.playing == self.requested {
            return;
        }
        let Some(look) = &self.look else {
            if (now - self.looked).abs() >= RETRY_SECONDS {
                self.looked = now;
                let (tx, rx) = channel();
                // Which others there are matters only to a player who asked for one, and asking
                // tries every format on each: every few seconds, beside the game, for nothing.
                let named = !self.requested.is_empty();
                std::thread::spawn(move || {
                    let default = Audio::default_device().and_then(|(_, name)| name);
                    let all = if named { Audio::output_devices() } else { Vec::new() };
                    let _ = tx.send(Devices { default, all });
                });
                self.look = Some(rx);
            }
            return;
        };
        match look.try_recv() {
            Ok(devices) => {
                self.look = None;
                // On the default device, SDL moves the sound with the system's default itself.
                #[cfg(not(any(windows, target_os = "macos")))]
                if let Some(name) = self.stream.as_ref().map(sb4_sdl::Playback::device_name).filter(|n| !n.is_empty() && *n != self.playing) {
                    if self.status == format!("Playing on {}", self.playing) {
                        self.status = format!("Playing on {name}");
                    }
                    self.playing = name;
                }
                let there = !self.requested.is_empty() && devices.all.contains(&self.requested);
                // Taken out and put back, one that refused is asked again.
                self.refused &= there;
                let wanted = if there && !self.refused { Some(self.requested.clone()) } else { devices.default };
                if let Some(wanted) = wanted.filter(|name| *name != self.playing && self.turned_down.as_ref() != Some(name)) {
                    // Kept until another plays: the new one may not take the sound.
                    let old = (self.stream.take(), self.voices.take(), self.device_rate, self.playing.clone(), self.gone.clone(), self.status.clone());
                    let shared_rate = self.shared.device_rate.load(Ordering::Relaxed);
                    self.open();
                    if self.stream.is_some() {
                        self.turned_down = None;
                    } else {
                        (self.stream, self.voices, self.device_rate, self.playing, self.gone, self.status) = old;
                        self.shared.device_rate.store(shared_rate, Ordering::Relaxed);
                        self.turned_down = Some(wanted);
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.look = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    /// Opens the device asked for, or the system's default one where that is not there or does
    /// not take the sound.
    fn open(&mut self) {
        self.stream = None;
        self.voices = None;
        let named = if self.requested.is_empty() { None } else { Audio::device_named(&self.requested) };
        if let Some(device) = named {
            match self.open_on(device) {
                Ok(name) => {
                    self.status = format!("Playing on {name}");
                    return;
                }
                Err(why) => {
                    eprintln!("{why}; trying the default device");
                    self.refused = true;
                }
            }
        }
        let Some((device, _)) = Audio::default_device() else {
            self.status = "No audio output device found".into();
            return;
        };
        self.status = match self.open_on(device) {
            Ok(name) if self.refused => format!("\"{}\" does not work; playing on {name}", self.requested),
            Ok(name) if !self.requested.is_empty() => format!("\"{}\" not found; playing on {name}", self.requested),
            Ok(name) => format!("Playing on {name}"),
            Err(why) => why,
        };
    }

    /// Plays on `device` from now on; its name, or why it cannot be.
    #[cfg(not(any(windows, target_os = "macos")))]
    fn open_on(&mut self, device: Device) -> Result<String, String> {
        self.gone = Arc::default();
        let (rate, _) = sb4_sdl::Playback::format(device)?;
        let (tx, rx) = channel::<Voice>();
        let mut mixer = Mixer::new(self.shared.clone(), rx, rate);
        // Stereo: SDL places it on the device's own speakers.
        let stream = sb4_sdl::Playback::open(device, rate, 2, Box::new(move |out| mixer.fill(out, 2)))?;
        let name = Some(stream.device_name()).filter(|n| !n.is_empty()).unwrap_or_else(|| sb4_sdl::device_name(device));
        self.stream = Some(stream);
        self.voices = Some(tx);
        self.device_rate = rate;
        self.playing = name.clone();
        Ok(name)
    }

    /// Plays on `device` from now on; its name, or why it cannot be.
    #[cfg(any(windows, target_os = "macos"))]
    fn open_on(&mut self, device: Device) -> Result<String, String> {
        self.gone = Arc::default();
        let name = device.name().unwrap_or_else(|_| "Unknown device".into());
        let config = match device.default_output_config() {
            Ok(config) => config,
            Err(e) => return Err(format!("{name}: {e}")),
        };
        let channels = config.channels() as usize;
        let rate = config.sample_rate().0;
        let (tx, rx) = channel::<Voice>();
        let mut mixer = Mixer::new(self.shared.clone(), rx, rate);
        let gone = self.gone.clone();
        let on_error = move |e: cpal::StreamError| {
            eprintln!("audio stream error: {e}");
            gone.store(true, Ordering::Relaxed);
        };
        let stream_config: cpal::StreamConfig = config.config();

        let built = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream(
                &stream_config,
                move |out: &mut [f32], _: &cpal::OutputCallbackInfo| mixer.fill(out, channels),
                on_error,
                None,
            ),
            cpal::SampleFormat::I16 => {
                let mut scratch: Vec<f32> = Vec::new();
                device.build_output_stream(
                    &stream_config,
                    move |out: &mut [i16], _: &cpal::OutputCallbackInfo| {
                        scratch.resize(out.len(), 0.0);
                        mixer.fill(&mut scratch, channels);
                        for (o, s) in out.iter_mut().zip(&scratch) {
                            *o = (s * 32767.0) as i16;
                        }
                    },
                    on_error,
                    None,
                )
            }
            cpal::SampleFormat::U16 => {
                let mut scratch: Vec<f32> = Vec::new();
                device.build_output_stream(
                    &stream_config,
                    move |out: &mut [u16], _: &cpal::OutputCallbackInfo| {
                        scratch.resize(out.len(), 0.0);
                        mixer.fill(&mut scratch, channels);
                        for (o, s) in out.iter_mut().zip(&scratch) {
                            *o = ((s * 0.5 + 0.5) * 65535.0) as u16;
                        }
                    },
                    on_error,
                    None,
                )
            }
            other => return Err(format!("{name}: unsupported sample format {other:?}")),
        };
        let stream = match built {
            Ok(stream) => stream,
            Err(e) => return Err(format!("{name}: {e}")),
        };
        stream.play().map_err(|e| format!("{name}: {e}"))?;
        self.stream = Some(Output { _stream: stream });
        self.voices = Some(tx);
        self.device_rate = rate;
        self.playing = name.clone();
        Ok(name)
    }

    pub fn is_open(&self) -> bool {
        self.stream.is_some()
    }

    /// Sets the music and effects volumes (0.0 to 1.0 each). Applied smoothly.
    pub fn set_levels(&self, music: f32, effects: f32) {
        self.shared
            .music_gain
            .store(music.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.shared
            .effects_gain
            .store(effects.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Replaces the music (or stops it with `None`). The new music starts from its beginning
    /// and fades in while the old one fades out.
    pub fn set_music(&self, music: Option<Music>) {
        if let Ok(mut slot) = self.shared.music.lock() {
            *slot = music;
            self.shared.music_version.fetch_add(1, Ordering::Release);
            self.shared.music_frames.store(0, Ordering::Relaxed);
        }
    }

    pub fn has_music(&self) -> bool {
        self.shared.music.lock().is_ok_and(|slot| slot.is_some())
    }

    /// The stream the music came from (its path under `files/`), if any is set.
    pub fn music_source(&self) -> Option<String> {
        self.shared
            .music
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|m| m.source.clone()))
    }

    /// Seconds the current music has been heard for (0 while no device is open).
    pub fn music_seconds_played(&self) -> f64 {
        let frames = self.shared.music_frames.load(Ordering::Relaxed);
        frames as f64 / self.shared.device_rate.load(Ordering::Relaxed).max(1) as f64
    }

    /// Plays a one-shot sound at its recorded pitch.
    pub fn play(&self, sound: &Sound, gain: f32) {
        if let Some(voices) = &self.voices {
            let _ = voices.send(Voice {
                samples: sound.samples.clone(),
                position: 0.0,
                step: sound.rate as f64 / self.device_rate as f64,
                gain,
            });
        }
    }
}

/// The shared controls' sounds play through the launcher's output.
impl sb4_look::ui::Sounds for Audio {
    fn play(&self, sound: &Sound, level: f32) {
        // The inherent method, not this one.
        Audio::play(self, sound, level);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer(device_rate: u32) -> (Mixer, Sender<Voice>, Arc<Shared>) {
        let shared = Arc::new(Shared::new(1.0));
        let (tx, rx) = channel();
        (Mixer::new(shared.clone(), rx, device_rate), tx, shared)
    }

    /// Music whose left channel counts frames in steps of 1000 and whose right is constant.
    fn counting_music(frames: usize, rate: u32, loop_start: usize, loop_end: usize) -> Music {
        let mut samples = Vec::new();
        for i in 0..frames {
            samples.push(((i % 30) as i16 + 1) * 1000);
            samples.push(16384);
        }
        Music {
            samples: Arc::new(samples),
            rate,
            loop_start,
            loop_end,
            source: "test".into(),
        }
    }

    fn set(shared: &Shared, music: Option<Music>) {
        *shared.music.lock().unwrap() = music;
        shared.music_version.fetch_add(1, Ordering::Release);
    }

    /// Runs the mixer and returns the left channel in the music's own steps of 1000.
    fn left(m: &mut Mixer, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; frames * 2];
        m.fill(&mut out, 2);
        out.chunks(2).map(|f| f[0] * 32.768).collect()
    }

    /// Lets the mixer pick the music up, then skips the fade-in and the volume glide so the
    /// values can be compared exactly.
    fn settle(m: &mut Mixer) {
        let mut warm = vec![0.0f32; 2];
        m.fill(&mut warm, 2);
        let playing = m.current.as_mut().unwrap();
        playing.position = 0.0;
        playing.fade = 1.0;
        m.leaving = None;
        m.music_gain = 1.0;
    }

    #[test]
    fn silence_until_there_is_something_to_play() {
        let (mut m, _tx, _shared) = mixer(48_000);
        let mut out = vec![1.0f32; 64];
        m.fill(&mut out, 2);
        assert!(out.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn one_shot_plays_once_at_its_own_rate() {
        let (mut m, tx, _shared) = mixer(48_000);
        // 24 kHz sound on a 48 kHz device: each sample lasts two output frames.
        let samples: Arc<[f32]> = vec![0.0, 0.5, 1.0, 0.5, 0.0].into();
        tx.send(Voice {
            samples,
            position: 0.0,
            step: 0.5,
            gain: 1.0,
        })
        .unwrap();
        let mut out = vec![0.0f32; 32];
        m.fill(&mut out, 2);
        let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
        assert_eq!(
            &left[..9],
            &[0.0, 0.25, 0.5, 0.75, 1.0, 0.75, 0.5, 0.25, 0.0]
        );
        assert!(left[9..].iter().all(|s| *s == 0.0));
        assert_eq!(out[2], out[3], "both channels carry the sound");
        assert!(m.voices.is_empty(), "finished voices are dropped");
    }

    #[test]
    fn music_plays_through_then_repeats_its_loop() {
        let (mut m, _tx, shared) = mixer(32_000);
        // Six frames; after the sixth it goes back to the third.
        set(&shared, Some(counting_music(6, 32_000, 2, 6)));
        settle(&mut m);
        let heard: Vec<i32> = left(&mut m, 14).iter().map(|s| s.round() as i32).collect();
        assert_eq!(heard, vec![1, 2, 3, 4, 5, 6, 3, 4, 5, 6, 3, 4, 5, 6]);
    }

    #[test]
    fn music_is_resampled_to_the_device() {
        let (mut m, _tx, shared) = mixer(64_000);
        set(&shared, Some(counting_music(4, 32_000, 0, 4)));
        settle(&mut m);
        // Twice the rate: every other output frame is half-way between two music frames, and
        // the step from the last frame leads back to the first.
        let heard = left(&mut m, 9);
        let expect = [1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 2.5, 1.0];
        for (i, (h, e)) in heard.iter().zip(expect).enumerate() {
            assert!((h - e).abs() < 1e-3, "frame {i}: {h} vs {e}");
        }
    }

    #[test]
    fn replacing_the_music_restarts_and_fades_in_and_muting_glides() {
        let (mut m, _tx, shared) = mixer(32_000);
        set(&shared, Some(counting_music(8, 32_000, 0, 8)));
        let mut out = vec![0.0f32; 2 * 4];
        m.fill(&mut out, 2);
        assert!(m.current.is_some());
        assert!(out[1].abs() < 0.01, "new music starts quiet");
        assert!(m.current.as_ref().unwrap().position > 0.0);

        // Swapping it starts the new one from its beginning; the old one is kept to fade out.
        set(&shared, Some(counting_music(100, 32_000, 0, 100)));
        m.current.as_mut().unwrap().position = 5.0;
        m.current.as_mut().unwrap().fade = 1.0;
        let mut out = vec![0.0f32; 2];
        m.fill(&mut out, 2);
        let current = m.current.as_ref().unwrap();
        assert_eq!(current.position, 1.0);
        assert_eq!(current.music.samples.len(), 200);
        let leaving = m.leaving.as_ref().expect("the old track fades out");
        assert_eq!(leaving.music.samples.len(), 16);
        assert!(leaving.fade > 0.99);
        // After a second it is gone.
        let mut out = vec![0.0f32; 2 * 40_000];
        m.fill(&mut out, 2);
        assert!(m.leaving.is_none());

        // Muting glides down rather than cutting off.
        m.current.as_mut().unwrap().fade = 1.0;
        m.music_gain = 1.0;
        shared.music_gain.store(0f32.to_bits(), Ordering::Relaxed);
        let mut out = vec![0.0f32; 2 * 20_000];
        m.fill(&mut out, 2);
        assert!(
            out[1] > 0.4,
            "first frame after muting is still near full volume"
        );
        assert!(out[out.len() - 1].abs() < 1e-4, "volume has reached zero");

        // Removing the music fades it out, then there is silence.
        shared.music_gain.store(1f32.to_bits(), Ordering::Relaxed);
        m.music_gain = 1.0;
        set(&shared, None);
        let mut out = vec![0.0f32; 2 * 40_000];
        m.fill(&mut out, 2);
        assert!(out[1].abs() > 0.01, "it does not stop dead");
        let mut out = vec![1.0f32; 8];
        m.fill(&mut out, 2);
        assert!(out.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn time_played_is_counted_from_each_new_track() {
        let (mut m, _tx, shared) = mixer(32_000);
        set(&shared, Some(counting_music(8, 32_000, 0, 8)));
        let mut out = vec![0.0f32; 2 * 16_000];
        m.fill(&mut out, 2);
        assert_eq!(shared.music_frames.load(Ordering::Relaxed), 16_000);
        set(&shared, Some(counting_music(8, 32_000, 0, 8)));
        let mut out = vec![0.0f32; 2 * 100];
        m.fill(&mut out, 2);
        assert_eq!(shared.music_frames.load(Ordering::Relaxed), 100);
    }

    #[test]
    fn mono_and_surround_layouts_are_filled() {
        let (mut m, tx, _shared) = mixer(48_000);
        let samples: Arc<[f32]> = vec![0.8; 64].into();
        tx.send(Voice {
            samples: samples.clone(),
            position: 0.0,
            step: 1.0,
            gain: 1.0,
        })
        .unwrap();
        let mut mono = vec![0.0f32; 8];
        m.fill(&mut mono, 1);
        assert!((mono[0] - 0.8).abs() < 1e-6);

        let (mut m, tx, _shared) = mixer(48_000);
        tx.send(Voice {
            samples,
            position: 0.0,
            step: 1.0,
            gain: 1.0,
        })
        .unwrap();
        let mut six = vec![9.0f32; 12];
        m.fill(&mut six, 6);
        assert_eq!(&six[..6], &[0.8, 0.8, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn output_is_clamped_and_voices_are_limited() {
        let (mut m, tx, _shared) = mixer(48_000);
        let samples: Arc<[f32]> = vec![0.9; 16].into();
        for _ in 0..40 {
            tx.send(Voice {
                samples: samples.clone(),
                position: 0.0,
                step: 1.0,
                gain: 1.0,
            })
            .unwrap();
        }
        let mut out = vec![0.0f32; 8];
        m.fill(&mut out, 2);
        assert_eq!(m.voices.len(), MAX_VOICES);
        assert!(out.iter().all(|s| *s <= 1.0));
        assert_eq!(out[0], 1.0);
    }

    #[test]
    fn silent_audio_accepts_every_call() {
        let audio = Audio::new("", true);
        assert!(!audio.is_open());
        audio.set_levels(0.5, 0.5);
        assert!(!audio.has_music());
        audio.set_music(Some(counting_music(4, 32_000, 0, 4)));
        assert!(audio.has_music());
        assert_eq!(audio.music_source().as_deref(), Some("test"));
        assert_eq!(audio.music_seconds_played(), 0.0);
        audio.set_music(None);
        assert!(!audio.has_music());
        audio.play(
            &Sound {
                samples: vec![0.0; 4].into(),
                rate: 32000.0,
                source: "t".into(),
            },
            1.0,
        );
    }
}
