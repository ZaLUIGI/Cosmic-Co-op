//! WASAPI shared-mode output through raw COM calls (Windows only).
//!
//! The stream is 32-bit float stereo at the device's own mix rate, so the Windows mixer only
//! has to place two channels (four, front and the side or back pair, for the console's surround
//! on a device with rear speakers); it is event driven, with a 20 ms buffer. If the device goes away
//! (unplugged, disabled, its format changed) the thread opens it, or the default device, again.
//! Playing on the default device, it follows Windows' default when that is changed to another,
//! and a device named in the settings that was not there is moved to when it comes.

#![allow(unsafe_op_in_unsafe_fn)]

use crate::output::{Feeder, Settings, Shared};
use crate::resample::Frame;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

type Hresult = i32;
type Handle = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
struct PropertyKey {
    fmtid: Guid,
    pid: u32,
}

/// PROPVARIANT: a type tag, three reserved words, then a union (`pwszVal` first).
#[repr(C, align(8))]
struct PropVariant {
    vt: u16,
    reserved: [u16; 3],
    data: [usize; 2],
}

#[repr(C, packed)]
struct WaveFormatExtensible {
    format_tag: u16,
    channels: u16,
    samples_per_sec: u32,
    avg_bytes_per_sec: u32,
    block_align: u16,
    bits_per_sample: u16,
    cb_size: u16,
    valid_bits_per_sample: u16,
    channel_mask: u32,
    sub_format: Guid,
}

const CLSID_MM_DEVICE_ENUMERATOR: Guid =
    Guid { data1: 0xBCDE0395, data2: 0xE52F, data3: 0x467C, data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E] };
const IID_IMM_DEVICE_ENUMERATOR: Guid =
    Guid { data1: 0xA95664D2, data2: 0x9614, data3: 0x4F35, data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6] };
const IID_IAUDIO_CLIENT: Guid =
    Guid { data1: 0x1CB9AD4C, data2: 0xDBFA, data3: 0x4C32, data4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2] };
const IID_IAUDIO_RENDER_CLIENT: Guid =
    Guid { data1: 0xF294ACFC, data2: 0x3146, data3: 0x4483, data4: [0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2, 0x60, 0xE2] };
const PKEY_DEVICE_FRIENDLY_NAME: PropertyKey = PropertyKey {
    fmtid: Guid { data1: 0xA45C254E, data2: 0xDF1C, data3: 0x4EFD, data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0] },
    pid: 14,
};
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: Guid =
    Guid { data1: 0x00000003, data2: 0x0000, data3: 0x0010, data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71] };

const COINIT_MULTITHREADED: u32 = 0;
const CLSCTX_ALL: u32 = 0x17;
const E_RENDER: u32 = 0;
const E_CONSOLE: u32 = 0;
const DEVICE_STATE_ACTIVE: u32 = 1;
const STGM_READ: u32 = 0;
const VT_LPWSTR: u16 = 31;
const AUDCLNT_SHAREMODE_SHARED: i32 = 0;
const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
const AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;
const AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 2;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SPEAKER_FRONT_LEFT_RIGHT: u32 = 3;
const SPEAKER_BACK_LEFT_RIGHT: u32 = 0x30;
const SPEAKER_SIDE_LEFT_RIGHT: u32 = 0x600;

/// The pair of speakers behind the listener that a device with `channels` and the speaker
/// `mask` (0: none said) has, if any: the side pair where it has one (5.1 and 7.1 as Windows
/// sets them up, where the surround speakers are), else the back pair.
fn rear_speakers(channels: u16, mask: u32) -> Option<u32> {
    if mask & SPEAKER_SIDE_LEFT_RIGHT == SPEAKER_SIDE_LEFT_RIGHT {
        Some(SPEAKER_SIDE_LEFT_RIGHT)
    } else if mask & SPEAKER_BACK_LEFT_RIGHT == SPEAKER_BACK_LEFT_RIGHT || (mask == 0 && channels >= 4) {
        Some(SPEAKER_BACK_LEFT_RIGHT)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sounds_behind_go_to_the_side_pair_where_there_is_one() {
        // 7.1 and 5.1 as Windows sets them up: the side pair.
        assert_eq!(rear_speakers(8, 0x63F), Some(SPEAKER_SIDE_LEFT_RIGHT));
        assert_eq!(rear_speakers(6, 0x60F), Some(SPEAKER_SIDE_LEFT_RIGHT));
        // 5.1 with back speakers, and four speakers.
        assert_eq!(rear_speakers(6, 0x3F), Some(SPEAKER_BACK_LEFT_RIGHT));
        assert_eq!(rear_speakers(4, 0x33), Some(SPEAKER_BACK_LEFT_RIGHT));
        // Stereo, and a centre and front pair only.
        assert_eq!(rear_speakers(2, 0x3), None);
        assert_eq!(rear_speakers(3, 0x7), None);
        // No mask said: four channels or more have speakers behind.
        assert_eq!(rear_speakers(6, 0), Some(SPEAKER_BACK_LEFT_RIGHT));
        assert_eq!(rear_speakers(2, 0), None);
    }
}
/// How often a playing stream looks whether the sound belongs on another device.
const LOOK_AGAIN: Duration = Duration::from_secs(2);
/// How long a device that was there but did not take the sound (in use on its own by another
/// program, say) is let be before it is tried again.
const REFUSED_FOR: Duration = Duration::from_secs(30);
/// The stream's buffer, in 100 ns units.
const BUFFER_DURATION: i64 = 200_000;

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> Hresult;
    fn CoUninitialize();
    fn CoCreateInstance(clsid: *const Guid, outer: *mut c_void, context: u32, iid: *const Guid, out: *mut *mut c_void) -> Hresult;
    fn CoTaskMemFree(p: *mut c_void);
    fn PropVariantClear(p: *mut PropVariant) -> Hresult;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(attributes: *mut c_void, manual_reset: i32, initial: i32, name: *const u16) -> Handle;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
}

#[link(name = "avrt")]
unsafe extern "system" {
    fn AvSetMmThreadCharacteristicsW(task: *const u16, index: *mut u32) -> Handle;
    fn AvRevertMmThreadCharacteristics(handle: Handle) -> i32;
}

/// An owned COM interface pointer.
struct Com(*mut c_void);

impl Com {
    /// The function in vtable slot `n`.
    unsafe fn slot<F: Copy>(&self, n: usize) -> F {
        let vtable = *(self.0 as *const *const *const c_void);
        std::mem::transmute_copy(&*vtable.add(n))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let release: unsafe extern "system" fn(*mut c_void) -> u32 = self.slot(2);
                release(self.0);
            }
        }
    }
}

fn check(hr: Hresult, what: &str) -> Result<(), String> {
    if hr < 0 {
        Err(format!("{what} failed ({:#010x})", hr as u32))
    } else {
        Ok(())
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

// Vtable slots, after IUnknown's three.
mod slot {
    pub const ENUM_AUDIO_ENDPOINTS: usize = 3;
    pub const GET_DEFAULT_AUDIO_ENDPOINT: usize = 4;
    pub const COLLECTION_GET_COUNT: usize = 3;
    pub const COLLECTION_ITEM: usize = 4;
    pub const DEVICE_ACTIVATE: usize = 3;
    pub const DEVICE_OPEN_PROPERTY_STORE: usize = 4;
    pub const DEVICE_GET_ID: usize = 5;
    pub const STORE_GET_VALUE: usize = 5;
    pub const CLIENT_INITIALIZE: usize = 3;
    pub const CLIENT_GET_BUFFER_SIZE: usize = 4;
    pub const CLIENT_GET_CURRENT_PADDING: usize = 6;
    pub const CLIENT_GET_MIX_FORMAT: usize = 8;
    pub const CLIENT_START: usize = 10;
    pub const CLIENT_STOP: usize = 11;
    pub const CLIENT_SET_EVENT_HANDLE: usize = 13;
    pub const CLIENT_GET_SERVICE: usize = 14;
    pub const RENDER_GET_BUFFER: usize = 3;
    pub const RENDER_RELEASE_BUFFER: usize = 4;
}

unsafe fn friendly_name(device: &Com) -> Option<String> {
    let open: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hresult =
        device.slot(slot::DEVICE_OPEN_PROPERTY_STORE);
    let mut store = Com(null_mut());
    if open(device.0, STGM_READ, &mut store.0) < 0 {
        return None;
    }
    let get: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariant) -> Hresult =
        store.slot(slot::STORE_GET_VALUE);
    let mut value = PropVariant { vt: 0, reserved: [0; 3], data: [0; 2] };
    if get(store.0, &PKEY_DEVICE_FRIENDLY_NAME, &mut value) < 0 {
        return None;
    }
    let mut name = None;
    let text = value.data[0] as *const u16;
    if value.vt == VT_LPWSTR && !text.is_null() {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        name = Some(String::from_utf16_lossy(std::slice::from_raw_parts(text, len)));
    }
    PropVariantClear(&mut value);
    name
}

/// The active output devices, each with its name.
unsafe fn active_devices(enumerator: &Com) -> Vec<(Com, Option<String>)> {
    let enumerate: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> Hresult =
        enumerator.slot(slot::ENUM_AUDIO_ENDPOINTS);
    let mut devices = Com(null_mut());
    if enumerate(enumerator.0, E_RENDER, DEVICE_STATE_ACTIVE, &mut devices.0) < 0 {
        return Vec::new();
    }
    let count_fn: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult = devices.slot(slot::COLLECTION_GET_COUNT);
    let item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hresult = devices.slot(slot::COLLECTION_ITEM);
    let mut count = 0;
    if count_fn(devices.0, &mut count) < 0 {
        return Vec::new();
    }
    let mut found = Vec::new();
    for i in 0..count {
        let mut device = Com(null_mut());
        if item(devices.0, i, &mut device.0) >= 0 {
            let name = friendly_name(&device);
            found.push((device, name));
        }
    }
    found
}

/// The active output device called `wanted`, if there is one.
unsafe fn find_device(enumerator: &Com, wanted: &str) -> Option<Com> {
    active_devices(enumerator).into_iter().find(|(_, name)| name.as_deref() == Some(wanted)).map(|(device, _)| device)
}

/// The device to play on: the one called `wanted` if it is there, else (or with no name) the
/// system's default one.
unsafe fn choose_device(enumerator: &Com, wanted: &str) -> Result<Com, String> {
    let named = if wanted.is_empty() { None } else { find_device(enumerator, wanted) };
    if let Some(device) = named {
        return Ok(device);
    }
    let default: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> Hresult = enumerator.slot(slot::GET_DEFAULT_AUDIO_ENDPOINT);
    let mut device = Com(null_mut());
    check(default(enumerator.0, E_RENDER, E_CONSOLE, &mut device.0), "finding the default output device")?;
    Ok(device)
}

/// What the system knows the device by that the sound belongs on (see [`choose_device`]).
unsafe fn current_device(wanted: &str) -> Option<String> {
    let mut enumerator = Com(null_mut());
    if CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, null_mut(), CLSCTX_ALL, &IID_IMM_DEVICE_ENUMERATOR, &mut enumerator.0) < 0 {
        return None;
    }
    device_id(&choose_device(&enumerator, wanted).ok()?)
}

/// What the system knows the device by, whatever its name.
unsafe fn device_id(device: &Com) -> Option<String> {
    let get: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> Hresult = device.slot(slot::DEVICE_GET_ID);
    let mut text: *mut u16 = null_mut();
    if get(device.0, &mut text) < 0 || text.is_null() {
        return None;
    }
    let len = (0..).take_while(|&i| *text.add(i) != 0).count();
    let id = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
    CoTaskMemFree(text as *mut c_void);
    Some(id)
}

/// The names of the active output devices, in the system's order, each once. Asked on a
/// thread of its own, so the caller's COM state does not matter.
pub fn devices() -> Vec<String> {
    let listing = std::thread::Builder::new().name("audio-devices".into()).spawn(|| unsafe {
        let com = CoInitializeEx(null_mut(), COINIT_MULTITHREADED) >= 0;
        let mut names: Vec<String> = Vec::new();
        {
            let mut enumerator = Com(null_mut());
            if CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, null_mut(), CLSCTX_ALL, &IID_IMM_DEVICE_ENUMERATOR, &mut enumerator.0) >= 0 {
                for (_, name) in active_devices(&enumerator) {
                    if let Some(name) = name
                        && !names.contains(&name)
                    {
                        names.push(name);
                    }
                }
            }
        }
        if com {
            CoUninitialize();
        }
        names
    });
    listing.ok().and_then(|thread| thread.join().ok()).unwrap_or_default()
}

struct Stream {
    client: Com,
    render: Com,
    event: Handle,
    rate: u32,
    buffer_frames: u32,
    name: String,
    /// For telling when the sound belongs on another device (see [`Stream::belongs_on`]): what
    /// the system knows this one by, the name it was opened for, and a device that turned the
    /// sound down, and when.
    id: Option<String>,
    wanted: String,
    refused: Option<(String, Instant)>,
    /// The stream has the game's back channels too, after the front ones.
    rear: bool,
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let stop: unsafe extern "system" fn(*mut c_void) -> Hresult = self.client.slot(slot::CLIENT_STOP);
            stop(self.client.0);
            CloseHandle(self.event);
        }
    }
}

enum Ended {
    Stopped,
    /// The sound belongs on another device now, which the system knows by this.
    Moved(String),
    Lost(String),
}

/// What a look at the devices found (see [`Stream::ask_where`]).
struct Look {
    /// The device the sound belongs on.
    on: Option<String>,
    /// The one asked for turned the sound down again.
    refused: Option<String>,
}

impl Stream {
    /// Opens the device called `wanted`, or the default one where that is not there or does not
    /// take the sound (which is said unless `quiet`).
    unsafe fn open(wanted: &str, quiet: bool, rear: bool) -> Result<Stream, String> {
        match Stream::open_on(wanted, rear) {
            Err(e) if !wanted.is_empty() => {
                let refused = current_device(wanted).map(|id| (id, Instant::now()));
                let mut stream = Stream::open_on("", rear)?;
                (stream.wanted, stream.refused) = (wanted.to_string(), refused);
                if !quiet {
                    eprintln!("[audio] {wanted}: {e}; playing on the default device for now");
                }
                Ok(stream)
            }
            opened => opened,
        }
    }

    /// Asks on a thread of its own which device the sound belongs on: another may have been made
    /// the system's default, or the one asked for may be back. (Looking through the devices takes
    /// longer than the sound may be late.) Nothing to ask on the device asked for by name. One that
    /// turned the sound down a while ago is tried there too, so that this stream is not left
    /// without sound each time for one that another program still keeps to itself.
    fn ask_where(&self) -> Option<Receiver<Look>> {
        if !self.wanted.is_empty() && self.wanted == self.name {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        // While the one asked for is let be, the default one is followed.
        let wanted = if self.refuses() { String::new() } else { self.wanted.clone() };
        let doubted = self.refused.as_ref().filter(|_| !self.refuses()).map(|(id, _)| id.clone());
        std::thread::Builder::new()
            .name("audio-look".into())
            .spawn(move || unsafe {
                let com = CoInitializeEx(null_mut(), COINIT_MULTITHREADED) >= 0;
                let mut look = Look { on: current_device(&wanted), refused: None };
                if doubted.is_some() && look.on == doubted && Stream::open_on(&wanted, false).is_err() {
                    look = Look { on: current_device(""), refused: doubted };
                }
                let _ = tx.send(look);
                if com {
                    CoUninitialize();
                }
            })
            .ok()
            .map(|_| rx)
    }

    /// Whether a device turned the sound down a short while ago.
    fn refuses(&self) -> bool {
        self.refused.as_ref().is_some_and(|(_, at)| at.elapsed() < REFUSED_FOR)
    }

    /// The other device `id` says the sound belongs on, if it does.
    fn belongs_on(&self, id: Option<String>) -> Option<String> {
        let let_be = |id: &String| self.refuses() && self.refused.as_ref().is_some_and(|(refused, _)| refused == id);
        id.filter(|id| self.id.as_ref().is_some_and(|mine| mine != id) && !let_be(id))
    }

    /// Opens the device called `wanted` (the default one for ""), with the game's back channels
    /// beside the front where `rear` and the device has speakers for them; as two channels, the
    /// sounds behind folded into the front, where the device does not take the four.
    unsafe fn open_on(wanted: &str, rear: bool) -> Result<Stream, String> {
        match Stream::open_as(wanted, rear) {
            // Only the stream's start, where the format is looked at, is tried again.
            Err(e) if rear && e.starts_with(Self::STARTING_A_STREAM) => {
                eprintln!("[audio] the console's surround: {e} with the rear speakers apart, so they are folded into the front");
                Stream::open_as(wanted, false)
            }
            opened => opened,
        }
    }

    /// What a stream's start that failed is called.
    const STARTING_A_STREAM: &str = "starting a stream";

    /// `open_on`, asking for the rear speakers apart where `rear`.
    unsafe fn open_as(wanted: &str, rear: bool) -> Result<Stream, String> {
        let mut enumerator = Com(null_mut());
        check(
            CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, null_mut(), CLSCTX_ALL, &IID_IMM_DEVICE_ENUMERATOR, &mut enumerator.0),
            "creating the device enumerator",
        )?;
        let device = choose_device(&enumerator, wanted)?;
        let id = device_id(&device);
        let name = friendly_name(&device).unwrap_or_else(|| "unnamed device".into());

        let activate: unsafe extern "system" fn(*mut c_void, *const Guid, u32, *mut c_void, *mut *mut c_void) -> Hresult =
            device.slot(slot::DEVICE_ACTIVATE);
        let mut client = Com(null_mut());
        check(activate(device.0, &IID_IAUDIO_CLIENT, CLSCTX_ALL, null_mut(), &mut client.0), "opening the device")?;

        let mix_format: unsafe extern "system" fn(*mut c_void, *mut *mut u8) -> Hresult = client.slot(slot::CLIENT_GET_MIX_FORMAT);
        let mut mix: *mut u8 = null_mut();
        check(mix_format(client.0, &mut mix), "reading the device's format")?;
        let rate = (mix.add(4) as *const u32).read_unaligned().max(crate::output::GAME_RATE);
        let channels = (mix.add(2) as *const u16).read_unaligned();
        let extensible = (mix as *const u16).read_unaligned() == WAVE_FORMAT_EXTENSIBLE && (mix.add(16) as *const u16).read_unaligned() >= 22;
        let mask = if extensible { (mix.add(20) as *const u32).read_unaligned() } else { 0 };
        CoTaskMemFree(mix as *mut c_void);
        let behind = rear_speakers(channels, mask).filter(|_| rear);
        if rear {
            match behind {
                Some(SPEAKER_SIDE_LEFT_RIGHT) => eprintln!("[audio] the console's surround: the sounds behind on {name}'s side speakers"),
                Some(_) => eprintln!("[audio] the console's surround: the sounds behind on {name}'s back speakers"),
                None => eprintln!("[audio] the console's surround: {name} has no rear speakers, so the sounds behind are folded into the front"),
            }
        }
        let (channels, channel_mask) = match behind {
            Some(pair) => (4u16, SPEAKER_FRONT_LEFT_RIGHT | pair),
            None => (2, SPEAKER_FRONT_LEFT_RIGHT),
        };
        let format = WaveFormatExtensible {
            format_tag: WAVE_FORMAT_EXTENSIBLE,
            channels,
            samples_per_sec: rate,
            avg_bytes_per_sec: rate * 4 * channels as u32,
            block_align: 4 * channels,
            bits_per_sample: 32,
            cb_size: 22,
            valid_bits_per_sample: 32,
            channel_mask,
            sub_format: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        };
        let initialize: unsafe extern "system" fn(*mut c_void, i32, u32, i64, i64, *const WaveFormatExtensible, *const Guid) -> Hresult =
            client.slot(slot::CLIENT_INITIALIZE);
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        check(
            initialize(client.0, AUDCLNT_SHAREMODE_SHARED, flags, BUFFER_DURATION, 0, &format, std::ptr::null()),
            Self::STARTING_A_STREAM,
        )?;

        let event = CreateEventW(null_mut(), 0, 0, std::ptr::null());
        if event.is_null() {
            return Err("could not create an event".into());
        }
        let set_event: unsafe extern "system" fn(*mut c_void, Handle) -> Hresult = client.slot(slot::CLIENT_SET_EVENT_HANDLE);
        if let Err(e) = check(set_event(client.0, event), "setting the stream's event") {
            CloseHandle(event);
            return Err(e);
        }
        let buffer_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult = client.slot(slot::CLIENT_GET_BUFFER_SIZE);
        let get_service: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult =
            client.slot(slot::CLIENT_GET_SERVICE);
        let mut buffer_frames = 0;
        let mut render = Com(null_mut());
        let opened = check(buffer_size(client.0, &mut buffer_frames), "reading the buffer size")
            .and_then(|_| check(get_service(client.0, &IID_IAUDIO_RENDER_CLIENT, &mut render.0), "opening the render client"));
        if let Err(e) = opened {
            CloseHandle(event);
            return Err(e);
        }
        let stream = Stream { client, render, event, rate, buffer_frames, name, id, wanted: wanted.to_string(), refused: None, rear: behind.is_some() };
        // Start from a buffer of silence.
        let mut data = null_mut();
        let get_buffer: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u8) -> Hresult =
            stream.render.slot(slot::RENDER_GET_BUFFER);
        let release_buffer: unsafe extern "system" fn(*mut c_void, u32, u32) -> Hresult =
            stream.render.slot(slot::RENDER_RELEASE_BUFFER);
        check(get_buffer(stream.render.0, buffer_frames, &mut data), "filling the buffer")?;
        check(release_buffer(stream.render.0, buffer_frames, AUDCLNT_BUFFERFLAGS_SILENT), "filling the buffer")?;
        let start: unsafe extern "system" fn(*mut c_void) -> Hresult = stream.client.slot(slot::CLIENT_START);
        check(start(stream.client.0), "starting playback")?;
        Ok(stream)
    }

    unsafe fn play(&mut self, shared: &Shared) -> Ended {
        let padding_fn: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult = self.client.slot(slot::CLIENT_GET_CURRENT_PADDING);
        let get_buffer: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u8) -> Hresult = self.render.slot(slot::RENDER_GET_BUFFER);
        let release_buffer: unsafe extern "system" fn(*mut c_void, u32, u32) -> Hresult = self.render.slot(slot::RENDER_RELEASE_BUFFER);
        let mut feeder = Feeder::new(self.rate, shared.volume());
        let mut frames: Vec<Frame> = vec![[0.0; 2]; self.buffer_frames as usize];
        // With rear speakers: the back channels, and the two put together for the device.
        let mut rear: Vec<Frame> = if self.rear { frames.clone() } else { Vec::new() };
        let mut four: Vec<[f32; 4]> = if self.rear { vec![[0.0; 4]; frames.len()] } else { Vec::new() };
        let mut looked = Instant::now();
        let mut awake = crate::output::Awake::new();
        let mut asked: Option<Receiver<Look>> = None;
        loop {
            if shared.stop.load(Ordering::Relaxed) {
                return Ended::Stopped;
            }
            if let Some(look) = asked.as_ref().and_then(|asked| asked.try_recv().ok()) {
                asked = None;
                looked = Instant::now();
                if let Some(refused) = look.refused {
                    self.refused = Some((refused, looked));
                }
                if let Some(id) = self.belongs_on(look.on) {
                    return Ended::Moved(id);
                }
            } else if asked.is_none() && looked.elapsed() >= LOOK_AGAIN {
                looked = Instant::now();
                asked = self.ask_where();
            }
            WaitForSingleObject(self.event, 100);
            let mut padding = 0;
            if let Err(e) = check(padding_fn(self.client.0, &mut padding), "reading the buffer's fill") {
                return Ended::Lost(e);
            }
            let free = self.buffer_frames.saturating_sub(padding) as usize;
            if free == 0 {
                continue;
            }
            let gaps = feeder.gaps;
            shared.brief(&mut feeder);
            match self.rear {
                true => feeder.fill_with_rear(&mut shared.queue.lock().unwrap(), &mut frames[..free], &mut rear[..free]),
                false => feeder.fill(&mut shared.queue.lock().unwrap(), &mut frames[..free]),
            }
            // Hushed with the game's sound: the remote's fades with its own short ramp.
            let heard = if shared.hushed.load(std::sync::atomic::Ordering::Relaxed) { 0.0 } else { 1.0 };
            for speaker in &shared.speakers {
                speaker.lock().unwrap().mix_into(&mut frames[..free], self.rate, shared.effects() * shared.volume() * heard);
            }
            if feeder.gaps != gaps {
                eprintln!("[audio] the game's sound arrived late; gap {} in playback", feeder.gaps);
            }
            awake.over(&mut frames[..free]);
            let mut data = null_mut();
            if let Err(e) = check(get_buffer(self.render.0, free as u32, &mut data), "writing the buffer") {
                return Ended::Lost(e);
            }
            if self.rear {
                for ((out, f), r) in four.iter_mut().zip(&frames[..free]).zip(&rear[..free]) {
                    *out = [f[0], f[1], r[0], r[1]];
                }
                std::ptr::copy_nonoverlapping(four.as_ptr() as *const u8, data, free * std::mem::size_of::<[f32; 4]>());
            } else {
                std::ptr::copy_nonoverlapping(frames.as_ptr() as *const u8, data, free * std::mem::size_of::<Frame>());
            }
            if let Err(e) = check(release_buffer(self.render.0, free as u32, 0), "writing the buffer") {
                return Ended::Lost(e);
            }
        }
    }
}

/// The audio thread: opens the device, reports the outcome on `ready`, then plays until asked
/// to stop, reopening the device if it is lost.
pub fn run(shared: Arc<Shared>, settings: Settings, ready: Sender<Result<String, String>>) {
    unsafe {
        let com = CoInitializeEx(null_mut(), COINIT_MULTITHREADED) >= 0;
        let mut task = 0;
        let task_name = wide("Pro Audio");
        let mmcss = AvSetMmThreadCharacteristicsW(task_name.as_ptr(), &mut task);
        let mut ready = Some(ready);
        // The stream to go on with, when one is open already.
        let mut next: Option<Stream> = None;
        while !shared.stop.load(Ordering::Relaxed) {
            match next.take().map_or_else(|| Stream::open(&settings.device, false, settings.rear), Ok) {
                Ok(mut stream) => {
                    shared.device.lock().unwrap().clone_from(&stream.name);
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Ok(stream.name.clone()));
                    }
                    match stream.play(&shared) {
                        Ended::Stopped => break,
                        // The old stream goes once the new one plays: a device that does not take
                        // the sound leaves it where it was.
                        Ended::Moved(id) => match Stream::open(&settings.device, stream.refused.is_some(), settings.rear) {
                            // It still does not take the sound, and the default one is this one.
                            Ok(new) if new.id == stream.id => {
                                stream.refused = Some((id, Instant::now()));
                                next = Some(stream);
                            }
                            Ok(new) => {
                                eprintln!("[audio] moving from {} to {}", stream.name, new.name);
                                shared.drop_stale();
                                next = Some(new);
                            }
                            Err(e) => {
                                eprintln!("[audio] {e}; staying on {}", stream.name);
                                stream.refused = Some((id, Instant::now()));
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
        if !mmcss.is_null() {
            AvRevertMmThreadCharacteristics(mmcss);
        }
        if com {
            CoUninitialize();
        }
    }
}
