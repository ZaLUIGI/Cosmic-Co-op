//! Gamepads through SDL 3, for what XInput and the plain gamepad list cannot give: a
//! PlayStation or Switch pad's motion sensors and touchpad, and their rumble. On Linux every
//! gamepad is read here.
//!
//! SDL is not linked: its library (`SDL3.dll` on Windows, `libSDL3.dylib` on macOS) is loaded
//! when the program starts reading gamepads, if one lies where [`Api::load`] looks, and its
//! functions are called through the declarations below (SDL 3.2's, from its own headers;
//! `bool` is C's, one byte). Without the file, or with one that is too old or lacks a
//! function, there is no SDL and the gamepads are read as before (`other.rs`). On Linux the
//! system's SDL 3 is loaded (see `sb4_sdl`), and without it no gamepad is read.
//!
//! SDL runs on a thread of its own, which reads the gamepads every few milliseconds: SDL
//! watches for gamepads coming and going through a window of that thread, which only that
//! thread can look at, while the input host is asked for gamepads from the game's thread and
//! the window's. Reading this often also catches every turn of a pad between two of the
//! game's reads, and the thread keeps the motors' orders fresh.
//!
//! On Windows, XInput's own gamepads stay XInput's (`xinput.rs`): SDL lists them too, as Xbox
//! pads, and those are left out here so that none is read twice. macOS and Linux have no XInput,
//! so SDL serves every gamepad there.
//!
//! On macOS SDL is started for gamepads alone (never video, which would want the main
//! thread) and is read from the one thread that started it: its IOKit and HID drivers
//! listen for gamepads coming and going on the run loop of the thread that initialised them.
//! A Bluetooth pad is read through HID, which the system may keep from the game until the
//! player allows it under Privacy & Security, Input Monitoring: then the pad is paired but
//! SDL lists no gamepad, and the game plays on the keyboard and mouse.

use std::io::Write as _;
use crate::{Connected, Motion, Pad};
use sb4_settings::{PadAxis, PadButton, PadKind};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetProcAddress, LoadLibraryW};

/// The file SDL is loaded from, as the player knows it: named in what is said when it is
/// missing.
#[cfg(windows)]
const LIBRARY: &str = "SDL3.dll";
#[cfg(target_os = "macos")]
const LIBRARY: &str = "libSDL3.dylib";

/// The loaded library. Windows keeps it for as long as the program runs; on macOS it is held
/// by [`Api`], so that it stays loaded as long as the function pointers taken from it.
#[cfg(windows)]
type Module = windows_sys::Win32::Foundation::HMODULE;
#[cfg(target_os = "macos")]
type Module = libloading::Library;

/// SDL's `SDL_Gamepad`, only ever held by pointer.
#[repr(C)]
struct Gamepad {
    _opaque: [u8; 0],
}

/// SDL's `SDL_GUID`, returned by value.
#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data: [u8; 16],
}

/// `SDL_INIT_GAMEPAD` (which brings the joysticks and the events with it).
#[cfg(any(windows, target_os = "macos"))]
const INIT_GAMEPAD: u32 = 0x0000_2000;
/// The oldest SDL whose functions are declared here: 3.2.0, as `SDL_GetVersion` packs it.
#[cfg(any(windows, target_os = "macos"))]
const OLDEST: c_int = 3_002_000;

/// `SDL_GamepadType`.
mod kind {
    pub const XBOX360: i32 = 2;
    pub const XBOXONE: i32 = 3;
    pub const PS3: i32 = 4;
    pub const PS5: i32 = 6;
    pub const SWITCH_PRO: i32 = 7;
    pub const SWITCH_JOYCON_PAIR: i32 = 10;
    /// Valve's own: the Steam Controller (both of them) and the Steam Deck's.
    pub const STEAM: i32 = 12;
}

/// The mark SDL puts in a gamepad's GUID when it reads that gamepad through XInput (what its
/// own `SDL_IsJoystickXInput` looks at).
const GUID_XINPUT: (usize, u8) = (14, b'x');

/// `SDL_SensorType`s, each sense's in the order they are looked for: a pad's own, else (two
/// Joy-Cons joined into one pad) the right Joy-Con's, the one held as the remote was, else the
/// left's.
const GYROS: [c_int; 3] = [2, 6, 4];
const ACCELS: [c_int; 3] = [1, 5, 3];
/// `SDL_STANDARD_GRAVITY`: the accelerometer reports metres per second squared.
const GRAVITY: f32 = 9.80665;

/// `SDL_GamepadButton` for each of the pad's buttons that SDL has a button for. Both name the
/// face buttons by where they sit. The triggers are axes in SDL. Last the buttons on the back
/// (a Steam Controller's L4, R4, L5 and R5) and the touchpad's click (a Steam Controller's left
/// trackpad's, a PlayStation pad's touchpad's).
const BUTTONS: [(PadButton, c_int); 20] = [
    (PadButton::South, 0),
    (PadButton::East, 1),
    (PadButton::West, 2),
    (PadButton::North, 3),
    (PadButton::Select, 4),
    (PadButton::Mode, 5),
    (PadButton::Start, 6),
    (PadButton::LeftThumb, 7),
    (PadButton::RightThumb, 8),
    (PadButton::LeftTrigger, 9),
    (PadButton::RightTrigger, 10),
    (PadButton::DPadUp, 11),
    (PadButton::DPadDown, 12),
    (PadButton::DPadLeft, 13),
    (PadButton::DPadRight, 14),
    (PadButton::RightPaddle1, 16),
    (PadButton::LeftPaddle1, 17),
    (PadButton::RightPaddle2, 18),
    (PadButton::LeftPaddle2, 19),
    (PadButton::LeftPad, 20),
];

/// `SDL_GAMEPAD_BUTTON_MISC2`, which on a Steam Controller of 2026 is the right trackpad's click
/// (on other pads, when they have it, something else: it is read on Valve's own alone).
const STEAM_RIGHT_PAD: c_int = 21;

/// `SDL_GamepadAxis` for each axis, and whether SDL's runs the other way (its sticks are
/// negative upwards).
const AXES: [(PadAxis, c_int, bool); 6] = [
    (PadAxis::LeftStickX, 0, false),
    (PadAxis::LeftStickY, 1, true),
    (PadAxis::RightStickX, 2, false),
    (PadAxis::RightStickY, 3, true),
    (PadAxis::LeftZ, 4, false),
    (PadAxis::RightZ, 5, false),
];

/// The functions of SDL that are used, as its headers declare them.
struct Api {
    /// The library the functions below are in, kept loaded while they are used.
    #[cfg(target_os = "macos")]
    _library: Module,
    /// As `SDL_GetVersion` packs it.
    version: c_int,
    set_hint: unsafe extern "C" fn(*const c_char, *const c_char) -> bool,
    #[cfg(any(windows, target_os = "macos"))]
    init: unsafe extern "C" fn(u32) -> bool,
    #[cfg(any(windows, target_os = "macos"))]
    quit: unsafe extern "C" fn(),
    get_error: unsafe extern "C" fn() -> *const c_char,
    free: unsafe extern "C" fn(*mut c_void),
    set_gamepad_events_enabled: unsafe extern "C" fn(bool),
    set_joystick_events_enabled: unsafe extern "C" fn(bool),
    update_gamepads: unsafe extern "C" fn(),
    get_gamepads: unsafe extern "C" fn(*mut c_int) -> *mut u32,
    get_gamepad_guid_for_id: unsafe extern "C" fn(u32) -> Guid,
    open_gamepad: unsafe extern "C" fn(u32) -> *mut Gamepad,
    close_gamepad: unsafe extern "C" fn(*mut Gamepad),
    gamepad_connected: unsafe extern "C" fn(*mut Gamepad) -> bool,
    get_gamepad_name: unsafe extern "C" fn(*mut Gamepad) -> *const c_char,
    get_gamepad_vendor: unsafe extern "C" fn(*mut Gamepad) -> u16,
    get_gamepad_type: unsafe extern "C" fn(*mut Gamepad) -> c_int,
    get_gamepad_button: unsafe extern "C" fn(*mut Gamepad, c_int) -> bool,
    get_gamepad_axis: unsafe extern "C" fn(*mut Gamepad, c_int) -> i16,
    gamepad_has_sensor: unsafe extern "C" fn(*mut Gamepad, c_int) -> bool,
    set_gamepad_sensor_enabled: unsafe extern "C" fn(*mut Gamepad, c_int, bool) -> bool,
    get_gamepad_sensor_data: unsafe extern "C" fn(*mut Gamepad, c_int, *mut f32, c_int) -> bool,
    get_num_gamepad_touchpads: unsafe extern "C" fn(*mut Gamepad) -> c_int,
    get_gamepad_touchpad_finger: unsafe extern "C" fn(*mut Gamepad, c_int, c_int, *mut bool, *mut f32, *mut f32, *mut f32) -> bool,
    rumble_gamepad: unsafe extern "C" fn(*mut Gamepad, u16, u16, u32) -> bool,
    /// For a Steam Controller's haptics ([`triton`]): the HID device SDL reads it through,
    /// opened a second time to send it the reports SDL has no call for.
    get_gamepad_path: unsafe extern "C" fn(*mut Gamepad) -> *const c_char,
    hid_open_path: unsafe extern "C" fn(*const c_char) -> *mut HidDevice,
    hid_write: unsafe extern "C" fn(*mut HidDevice, *const u8, usize) -> c_int,
    hid_close: unsafe extern "C" fn(*mut HidDevice) -> c_int,
}

/// A Steam Controller of 2026 (Valve's "Triton"), as SDL's driver for it reads it: its
/// trackpads' clicks, which the game decides from how hard they are pressed, and the reports
/// its haptics take, which SDL does not send (its own rumble moves the haptics as two motors
/// would, which feels coarse on them). The layouts are those of Valve's headers in SDL
/// (`src/joystick/hidapi/steam/controller_structs.h`): output reports, the report's number
/// first. Tried by hand on a controller on its cable (Dec 2026): the pulse and tick reports of
/// the first Steam Controller and the Deck (feature reports `0x8F` and `0xEA`) are refused.
mod triton {
    /// Its product numbers under Valve's: on its cable, over Bluetooth, through its puck (and the
    /// puck of the controllers that share it).
    pub const PRODUCTS: [u16; 4] = [0x1302, 0x1303, 0x1304, 0x1305];
    pub const BLUETOOTH: u16 = 0x1303;
    /// Valve's USB maker number.
    pub const VALVE: u16 = 0x28DE;
    /// Which haptic: the right, the left, both. (The other way round from the header's note for
    /// Valve's older controllers, 1 the left: felt by hand on this one, and Steam ticks the right
    /// trackpad on 1.)
    pub const RIGHT: u8 = 1;
    pub const LEFT: u8 = 2;
    pub const BOTH: u8 = 3;
    /// `ID_OUT_REPORT_HAPTIC_COMMAND`: one of the haptics' own effects, at a gain in decibels.
    pub fn command(side: u8, effect: u8, gain_db: i8) -> [u8; 4] {
        [0x82, side, effect, gain_db as u8]
    }
    /// The effects of [`command`]: off, a tick (a click is the same tick, louder).
    pub const OFF: u8 = 0;
    pub const TICK: u8 = 1;
    /// `ID_OUT_REPORT_HAPTIC_LFO_TONE`: a tone of `hz` for `ms`, at a gain in decibels.
    pub fn tone(side: u8, gain_db: i8, hz: u16, ms: u16) -> [u8; 10] {
        let (hz, ms) = (hz.to_le_bytes(), ms.to_le_bytes());
        [0x83, side, gain_db as u8, hz[0], hz[1], ms[0], ms[1], 0, 0, 0]
    }
    /// As Steam does it, read off the controller's USB in Steam's desktop layout (Dec 2026): a
    /// tick at -9 dB under the thumb as it is drawn across the trackpad, and the same tick at
    /// full strength as the pad is clicked in and again as it is let out (`82 01 01 f7`, `82 01
    /// 01 00`). For the Wii Remote's motor, the player's choice among those tried: a steady tone
    /// at 160 Hz, smoother than the two motors' speeds SDL's rumble sends.
    pub const TICK_DB: i8 = -9;
    pub const CLICK_DB: i8 = 0;
    /// How far (trackpad widths) the thumb or the pointer's glide goes between two ticks; and
    /// how many ticks may be owed at once, so a fast swipe does not leave a trail of them after
    /// it (they go one a poll, about 4 ms apart, as one in the same moment would be lost).
    pub const TICK_STEP: f32 = 0.02;
    pub const TICKS_OWED: f32 = 3.0;
    pub const RUMBLE_HZ: u16 = 160;
    /// How long each of the rumble's tones lasts: given again every `RUMBLE_AGAIN`, longer, so
    /// one runs into the next and a stuck game's stops of itself.
    pub const RUMBLE_MS: u16 = 150;
    /// How hard a trackpad is pressed (SDL's pressure, the report's over 32768) to click it in,
    /// and how little to let it out. Read from the controller (Dec 2026): a thumb resting or
    /// drawn reads up to about 0.035 (1100 in the report), a press meant as a click goes past
    /// 0.24 (8000) and often 0.5, and the controller's own click bit comes at about 0.12
    /// (3950). The pad has no switch under it: what clicks is the haptic, sent as the press
    /// crosses the line, a little before the controller's own bit.
    pub const CLICK_IN: f32 = 3000.0 / 32768.0;
    pub const CLICK_OUT: f32 = 1800.0 / 32768.0;
    /// A trackpad held in, from how hard it is pressed now and whether it was in.
    pub fn clicked(pressure: f32, was: bool) -> bool {
        pressure >= if was { CLICK_OUT } else { CLICK_IN }
    }
}

/// The file `name` beside the running program, as a wide string for the system.
#[cfg(windows)]
fn beside_the_program(name: &str) -> Option<Vec<u16>> {
    let mut path = [0u16; 1024];
    let length = unsafe { GetModuleFileNameW(std::ptr::null_mut(), path.as_mut_ptr(), path.len() as u32) } as usize;
    let folder = path[..length.min(path.len())].iter().rposition(|&c| c == b'\\' as u16)?;
    Some(path[..=folder].iter().copied().chain(name.encode_utf16()).chain(Some(0)).collect())
}

/// Loads `SDL3.dll` from beside the program, else from the folder `also` (the launcher's second
/// place: the game's own folder, where a build puts it beside the game). Always by its whole
/// path, and nowhere else: a file of that name found on the search path could be anybody's.
#[cfg(windows)]
fn open_library(also: Option<&Path>) -> Result<Module, String> {
    use std::os::windows::ffi::OsStrExt;
    let beside = beside_the_program(LIBRARY).ok_or("the program's own folder is unknown")?;
    let other = also.map(|folder| folder.join(LIBRARY).as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>());
    for path in std::iter::once(beside).chain(other) {
        let module = unsafe { LoadLibraryW(path.as_ptr()) };
        if !module.is_null() {
            return Ok(module);
        }
    }
    Err(match also {
        Some(folder) => format!("no {LIBRARY} that loads beside the program or in {}", folder.display()),
        None => format!("no {LIBRARY} that loads beside the program"),
    })
}

/// The function `name` (ending in a NUL) of the library, if it has one.
#[cfg(windows)]
fn symbol(module: &Module, name: &str) -> Option<*const c_void> {
    unsafe { GetProcAddress(*module, name.as_ptr()) }.map(|found| found as *const c_void)
}

/// The places `libSDL3.dylib` is looked for, the first that has the file winning: the
/// `SB4_SDL3_PATH` the player names (alone, when it is set), else beside the program, in the
/// `Frameworks` folder of an application bundle around it, then Homebrew's two folders.
#[cfg(target_os = "macos")]
fn library_places() -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    if let Some(named) = std::env::var_os("SB4_SDL3_PATH").filter(|named| !named.is_empty()) {
        return vec![PathBuf::from(named)];
    }
    let mut places = Vec::new();
    if let Some(folder) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|folder| folder.to_path_buf())) {
        places.push(folder.join(LIBRARY));
        places.push(folder.join("../Frameworks").join(LIBRARY));
    }
    places.push(PathBuf::from("/opt/homebrew/lib").join(LIBRARY));
    places.push(PathBuf::from("/usr/local/lib").join(LIBRARY));
    places
}

/// Loads `libSDL3.dylib` from the first of [`library_places`] that has it.
#[cfg(target_os = "macos")]
fn open_library() -> Result<Module, String> {
    let places = library_places();
    let Some(place) = places.iter().find(|place| place.exists()) else {
        return Err(format!("no {LIBRARY} beside the program, in ../Frameworks, in /opt/homebrew/lib or in /usr/local/lib (SB4_SDL3_PATH names another)"));
    };
    // Loading runs the library's own initialisers, which SDL's are harmless.
    unsafe { libloading::Library::new(place) }.map_err(|e| format!("{} would not load: {e}", place.display()))
}

/// The function `name` (ending in a NUL) of the library, if it has one.
#[cfg(target_os = "macos")]
fn symbol(module: &Module, name: &str) -> Option<*const c_void> {
    let found = unsafe { module.get::<*const c_void>(name.as_bytes()) }.ok()?;
    Some(*found)
}

impl Api {
    /// Loads SDL's library (see [`open_library`]) and looks up every function.
    // Each function's type is its field's.
    #[allow(clippy::missing_transmute_annotations)]
    #[cfg(any(windows, target_os = "macos"))]
    fn load(also: Option<&Path>) -> Result<Api, String> {
        #[cfg(windows)]
        let module = open_library(also)?;
        #[cfg(target_os = "macos")]
        let module = {
            // (macOS has its own places: see `library_places`.)
            let _ = also;
            open_library()?
        };
        // Each is a plain function pointer of the type the field declares.
        macro_rules! function {
            ($name:literal) => {{
                let found = symbol(&module, concat!($name, "\0")).ok_or_else(|| format!("{LIBRARY} has no {}", $name))?;
                unsafe { std::mem::transmute::<*const c_void, _>(found) }
            }};
        }
        let get_version: unsafe extern "C" fn() -> c_int = function!("SDL_GetVersion");
        let version = unsafe { get_version() };
        if version < OLDEST {
            return Err(format!("{LIBRARY} is version {version}, older than 3.2"));
        }
        Ok(Api {
            version,
            set_hint: function!("SDL_SetHint"),
            init: function!("SDL_Init"),
            quit: function!("SDL_Quit"),
            get_error: function!("SDL_GetError"),
            free: function!("SDL_free"),
            set_gamepad_events_enabled: function!("SDL_SetGamepadEventsEnabled"),
            set_joystick_events_enabled: function!("SDL_SetJoystickEventsEnabled"),
            update_gamepads: function!("SDL_UpdateGamepads"),
            get_gamepads: function!("SDL_GetGamepads"),
            get_gamepad_guid_for_id: function!("SDL_GetGamepadGUIDForID"),
            open_gamepad: function!("SDL_OpenGamepad"),
            close_gamepad: function!("SDL_CloseGamepad"),
            gamepad_connected: function!("SDL_GamepadConnected"),
            get_gamepad_name: function!("SDL_GetGamepadName"),
            get_gamepad_vendor: function!("SDL_GetGamepadVendor"),
            get_gamepad_type: function!("SDL_GetGamepadType"),
            get_gamepad_button: function!("SDL_GetGamepadButton"),
            get_gamepad_axis: function!("SDL_GetGamepadAxis"),
            gamepad_has_sensor: function!("SDL_GamepadHasSensor"),
            set_gamepad_sensor_enabled: function!("SDL_SetGamepadSensorEnabled"),
            get_gamepad_sensor_data: function!("SDL_GetGamepadSensorData"),
            get_num_gamepad_touchpads: function!("SDL_GetNumGamepadTouchpads"),
            get_gamepad_touchpad_finger: function!("SDL_GetGamepadTouchpadFinger"),
            rumble_gamepad: function!("SDL_RumbleGamepad"),
            get_gamepad_path: function!("SDL_GetGamepadPath"),
            hid_open_path: function!("SDL_hid_open_path"),
            hid_write: function!("SDL_hid_write"),
            hid_close: function!("SDL_hid_close"),
            #[cfg(target_os = "macos")]
            _library: module,
        })
    }

    /// Looks up every function in the system's SDL 3 (see `sb4_sdl`; there is no other place).
    #[cfg(not(any(windows, target_os = "macos")))]
    fn load(_also: Option<&Path>) -> Result<Api, String> {
        // Each is a plain function pointer of the type its field declares.
        macro_rules! function {
            ($name:literal) => {
                unsafe { sb4_sdl::function(concat!($name, "\0").as_bytes())? }
            };
        }
        let version = sb4_sdl::version()?;
        Ok(Api {
            version,
            set_hint: function!("SDL_SetHint"),
            get_error: function!("SDL_GetError"),
            free: function!("SDL_free"),
            set_gamepad_events_enabled: function!("SDL_SetGamepadEventsEnabled"),
            set_joystick_events_enabled: function!("SDL_SetJoystickEventsEnabled"),
            update_gamepads: function!("SDL_UpdateGamepads"),
            get_gamepads: function!("SDL_GetGamepads"),
            get_gamepad_guid_for_id: function!("SDL_GetGamepadGUIDForID"),
            open_gamepad: function!("SDL_OpenGamepad"),
            close_gamepad: function!("SDL_CloseGamepad"),
            gamepad_connected: function!("SDL_GamepadConnected"),
            get_gamepad_name: function!("SDL_GetGamepadName"),
            get_gamepad_vendor: function!("SDL_GetGamepadVendor"),
            get_gamepad_type: function!("SDL_GetGamepadType"),
            get_gamepad_button: function!("SDL_GetGamepadButton"),
            get_gamepad_axis: function!("SDL_GetGamepadAxis"),
            gamepad_has_sensor: function!("SDL_GamepadHasSensor"),
            set_gamepad_sensor_enabled: function!("SDL_SetGamepadSensorEnabled"),
            get_gamepad_sensor_data: function!("SDL_GetGamepadSensorData"),
            get_num_gamepad_touchpads: function!("SDL_GetNumGamepadTouchpads"),
            get_gamepad_touchpad_finger: function!("SDL_GetGamepadTouchpadFinger"),
            rumble_gamepad: function!("SDL_RumbleGamepad"),
            get_gamepad_path: function!("SDL_GetGamepadPath"),
            hid_open_path: function!("SDL_hid_open_path"),
            hid_write: function!("SDL_hid_write"),
            hid_close: function!("SDL_hid_close"),
        })
    }

    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    fn error(&self) -> String {
        let text = unsafe { (self.get_error)() };
        if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() }
    }
}

/// Held while a part of SDL is started: the gamepads' thread and the Wii Remotes' start theirs
/// about when the game first reads its controller, and SDL counts what is started without a
/// lock of its own. (On Linux `sb4_sdl` holds its own, which the window and the sound share.)
#[cfg(any(windows, target_os = "macos"))]
static STARTING: Mutex<()> = Mutex::new(());

use crate::pad_speaker::HidDevice;

/// SDL's `SDL_hid_device_info`, one of a list, laid out as its header has it. Only the path,
/// the two numbers and the next one are read.
#[repr(C)]
#[allow(dead_code)]
struct HidInfo {
    path: *mut c_char,
    vendor_id: u16,
    product_id: u16,
    serial_number: *mut c_void,
    release_number: u16,
    manufacturer_string: *mut c_void,
    product_string: *mut c_void,
    usage_page: u16,
    usage: u16,
    interface_number: c_int,
    interface_class: c_int,
    interface_subclass: c_int,
    interface_protocol: c_int,
    bus_type: c_int,
    next: *mut HidInfo,
}

/// A HID device SDL has open.
#[cfg_attr(test, allow(dead_code))]
pub(crate) struct HidOpen(*mut HidDevice);

/// SDL's functions for talking to a HID device in the device's own reports, which is how a Wii
/// Remote is read (`crate::wiimote`) everywhere but on Windows, where it is the second way
/// (see `wiimote/own.rs`). They need none of SDL's own start-up, and are called from the one
/// thread that loaded them.
#[cfg_attr(test, allow(dead_code))]
pub(crate) struct Hid {
    enumerate: unsafe extern "C" fn(u16, u16) -> *mut HidInfo,
    free_enumeration: unsafe extern "C" fn(*mut HidInfo),
    open_path: unsafe extern "C" fn(*const c_char) -> *mut HidDevice,
    write: unsafe extern "C" fn(*mut HidDevice, *const u8, usize) -> c_int,
    read_timeout: unsafe extern "C" fn(*mut HidDevice, *mut u8, usize, c_int) -> c_int,
    close: unsafe extern "C" fn(*mut HidDevice) -> c_int,
    get_error: unsafe extern "C" fn() -> *const c_char,
    /// The library the functions above are in, kept loaded while they are used.
    #[cfg(target_os = "macos")]
    _library: Module,
}

#[cfg_attr(test, allow(dead_code))]
impl Hid {
    /// Loads SDL's library (see [`open_library`]), looks up the HID functions and starts them.
    // Each function's type is its field's.
    #[allow(clippy::missing_transmute_annotations)]
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn load() -> Result<Hid, String> {
        #[cfg(windows)]
        let module = open_library(None)?;
        #[cfg(target_os = "macos")]
        let module = open_library()?;
        // Each is a plain function pointer of the type the field declares.
        macro_rules! function {
            ($name:literal) => {{
                let found = symbol(&module, concat!($name, "\0")).ok_or_else(|| format!("{LIBRARY} has no {}", $name))?;
                unsafe { std::mem::transmute::<*const c_void, _>(found) }
            }};
        }
        let get_version: unsafe extern "C" fn() -> c_int = function!("SDL_GetVersion");
        let version = unsafe { get_version() };
        if version < OLDEST {
            return Err(format!("{LIBRARY} is version {version}, older than 3.2"));
        }
        let start: unsafe extern "C" fn() -> c_int = function!("SDL_hid_init");
        let hid = Hid {
            enumerate: function!("SDL_hid_enumerate"),
            free_enumeration: function!("SDL_hid_free_enumeration"),
            open_path: function!("SDL_hid_open_path"),
            write: function!("SDL_hid_write"),
            read_timeout: function!("SDL_hid_read_timeout"),
            close: function!("SDL_hid_close"),
            get_error: function!("SDL_GetError"),
            #[cfg(target_os = "macos")]
            _library: module,
        };
        let _starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
        if unsafe { start() } != 0 {
            return Err(format!("SDL's HID devices would not start: {}", hid.error()));
        }
        Ok(hid)
    }

    /// Looks up the HID functions in the system's SDL 3 (see `sb4_sdl`) and starts them.
    #[cfg(not(any(windows, target_os = "macos")))]
    pub(crate) fn load() -> Result<Hid, String> {
        // Each is a plain function pointer of the type its field declares.
        macro_rules! function {
            ($name:literal) => {
                unsafe { sb4_sdl::function(concat!($name, "\0").as_bytes())? }
            };
        }
        sb4_sdl::version()?;
        let hid = Hid {
            enumerate: function!("SDL_hid_enumerate"),
            free_enumeration: function!("SDL_hid_free_enumeration"),
            open_path: function!("SDL_hid_open_path"),
            write: function!("SDL_hid_write"),
            read_timeout: function!("SDL_hid_read_timeout"),
            close: function!("SDL_hid_close"),
            get_error: function!("SDL_GetError"),
        };
        // (One start at a time with the window's, the sound's and the gamepads'.)
        sb4_sdl::start_hid()?;
        Ok(hid)
    }

    /// Every HID device of the maker `vendor` (0 for any maker's) that SDL lists: its path, to
    /// open it by, and its product number.
    pub(crate) fn list(&self, vendor: u16) -> Vec<(std::ffi::CString, u16)> {
        let first = unsafe { (self.enumerate)(vendor, 0) };
        let mut found: Vec<(std::ffi::CString, u16)> = Vec::new();
        let mut at = first;
        while !at.is_null() {
            // (SDL's own list, until it is freed below.)
            let info = unsafe { &*at };
            if !info.path.is_null() && (vendor == 0 || info.vendor_id == vendor) {
                let path = unsafe { CStr::from_ptr(info.path) }.to_owned();
                if found.iter().all(|(known, _)| *known != path) {
                    found.push((path, info.product_id));
                }
            }
            at = info.next;
        }
        if !first.is_null() {
            unsafe { (self.free_enumeration)(first) };
        }
        found
    }

    /// What SDL says went wrong last, on this thread.
    pub(crate) fn error(&self) -> String {
        let text = unsafe { (self.get_error)() };
        if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() }
    }

    pub(crate) fn open(&self, path: &CStr) -> Option<HidOpen> {
        let device = unsafe { (self.open_path)(path.as_ptr()) };
        (!device.is_null()).then_some(HidOpen(device))
    }

    /// Sends the device one report, its number first. False when it could not be sent.
    pub(crate) fn write(&self, device: &HidOpen, report: &[u8]) -> bool {
        unsafe { (self.write)(device.0, report.as_ptr(), report.len()) >= 0 }
    }

    /// Waits up to `wait` milliseconds for a report from the device, which comes with its number
    /// first: its length, 0 when none came, or `None` when the device cannot be read any more.
    pub(crate) fn read(&self, device: &HidOpen, report: &mut [u8], wait: i32) -> Option<usize> {
        let length = unsafe { (self.read_timeout)(device.0, report.as_mut_ptr(), report.len(), wait) };
        usize::try_from(length).ok()
    }

    pub(crate) fn close(&self, device: HidOpen) {
        unsafe { (self.close)(device.0) };
    }
}

/// How often the thread reads the gamepads.
const POLL: Duration = Duration::from_millis(4);
/// And between looks with none open (a gamepad plugged in is looked for every [`LOOK`]).
const POLL_IDLE: Duration = Duration::from_millis(250);
/// And while nobody has asked for them for [`SELDOM_AFTER`]: between two looks of the launcher
/// behind the game, which come four times a second. (No longer than this, as SDL empties the pads'
/// reports at each poll.)
const POLL_SELDOM: Duration = Duration::from_millis(50);
const SELDOM_AFTER: Duration = Duration::from_millis(50);
/// How often SDL is asked which gamepads there are.
const LOOK: Duration = Duration::from_secs(1);
/// How long one rumble order lasts (SDL's orders always have an end), and how often a running
/// motor's order is given again. SDL sends a pad nothing when the order is the same as the
/// last, only moving its end.
const RUMBLE_MS: u32 = 250;
const RUMBLE_AGAIN: Duration = Duration::from_millis(100);
/// The motors stop when the input host has not read the gamepads for this long (the game has
/// stopped reading its controller): a stuck game does not leave a pad shaking.
const STALE: Duration = Duration::from_millis(500);

/// What the thread has gathered of one gamepad since the input host last took it.
#[derive(Clone, Debug)]
struct Gathered {
    id: u32,
    name: String,
    kind: PadKind,
    pad: Pad,
    /// The turning speeds read, added up, and how many; and the mean of the last that were.
    turned: [f32; 3],
    turns: u32,
    last_turning: Option<[f32; 3]>,
    /// The push read furthest from the pad's weight (so a shake between two takes is seen), and
    /// the last push read.
    jolt: Option<[f32; 3]>,
    push: Option<[f32; 3]>,
    touch: Option<[f32; 2]>,
    /// It has any of the three.
    senses: bool,
    /// The touchpad points as Steam's trackpads do ([`Motion::trackball`]).
    trackball: bool,
}

impl Gathered {
    /// Drops the motion gathered so far (the turning, the hardest push): as when the game reads
    /// nothing for a while.
    fn forget(&mut self) {
        (self.turned, self.turns, self.last_turning, self.jolt) = ([0.0; 3], 0, None, None);
    }

    /// The gamepad as it is now, with its motion since the last take; starts gathering again.
    fn take(&mut self) -> Connected {
        let turning = (self.turns > 0).then(|| self.turned.map(|v| v / self.turns as f32)).or(self.last_turning);
        self.last_turning = turning;
        (self.turned, self.turns) = ([0.0; 3], 0);
        let push = self.jolt.take().or(self.push);
        let motion = self.senses.then_some(Motion { gyro: turning, accel: push, touch: self.touch, trackball: self.trackball });
        Connected { pad: self.pad, kind: self.kind, name: self.name.clone(), motion }
    }
}

/// How far a push (in g) is from the pad's weight alone.
fn off_weight(push: [f32; 3]) -> f32 {
    ((push[0] * push[0] + push[1] * push[1] + push[2] * push[2]).sqrt() - 1.0).abs()
}

/// What the thread and the input host share.
struct Shared {
    pads: Vec<Gathered>,
    /// How hard the motors run, 0 (off) to 1, and the name of the gamepad that runs at a level
    /// of its own (the second player's).
    level: f32,
    second: Option<(String, f32)>,
    /// The gamepad the first player plays on, while that player plays on one: whose grips play
    /// the first remote's sounds, and whose trackpad ticks.
    first: Option<String>,
    /// How far (trackpad widths) the pointing thumb, or the pointer's glide after it, has gone
    /// since the thread last looked: ticked under the thumb on a Steam Controller.
    travel: f32,
    /// When the input host last took the gamepads, and when anybody last asked for them.
    taken: Instant,
    asked: Instant,
    /// How many times the thread has given the motors their orders.
    orders: u64,
    /// SDL would not start, and why.
    failed: Option<String>,
}

/// How long the thread rests after a poll, with a gamepad `open` that it reads, and with `asked`
/// gone by since somebody wanted them.
fn rest(open: bool, asked: Duration) -> Duration {
    if !open {
        POLL_IDLE
    } else if asked >= SELDOM_AFTER {
        POLL_SELDOM
    } else {
        POLL
    }
}

/// SDL's gamepads, read on SDL's own thread.
pub struct Sdl {
    shared: Arc<Mutex<Shared>>,
    /// The thread, to be woken from a long rest.
    thread: Option<std::thread::Thread>,
}

impl Shared {
    fn new(pads: Vec<Gathered>, taken: Instant) -> Shared {
        Shared { pads, level: 0.0, second: None, first: None, travel: 0.0, taken, asked: taken, orders: 0, failed: None }
    }
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

impl Sdl {
    /// SDL, started for gamepads alone on a thread of its own, or why there is none. Only the
    /// library's loading is waited for: SDL starts on its thread meanwhile (starting its drivers
    /// can take a moment), and should it fail to, [`Sdl::failed`] says so.
    pub fn new() -> Result<Sdl, String> {
        Sdl::start(None)
    }

    /// As [`Sdl::new`], with SDL's library also looked for in `folder` where it is not beside the
    /// program (on Windows; elsewhere it has places of its own): the launcher's, as a build puts
    /// `SDL3.dll` beside the game.
    #[cfg_attr(any(test, target_os = "macos"), allow(dead_code))]
    pub fn new_also_in(folder: &Path) -> Result<Sdl, String> {
        Sdl::start(Some(folder.to_path_buf()))
    }

    fn start(also: Option<std::path::PathBuf>) -> Result<Sdl, String> {
        let shared = Arc::new(Mutex::new(Shared::new(Vec::new(), Instant::now())));
        let (started, result) = mpsc::channel();
        let theirs = shared.clone();
        let thread = std::thread::Builder::new()
            .name("sb4-sdl-gamepads".into())
            .spawn(move || {
                let api = match Api::load(also.as_deref()) {
                    Ok(api) => api,
                    Err(why) => {
                        let _ = started.send(Err(why));
                        return;
                    }
                };
                let _ = started.send(Ok(()));
                match Reader::start(api) {
                    Ok(mut reader) => {
                        let v = reader.api.version;
                        let reads = if cfg!(windows) { "the gamepads XInput does not" } else { "the gamepads" };
                        let _ = writeln!(std::io::stderr(), "[input] SDL {}.{}.{} reads {reads}", v / 1_000_000, v / 1000 % 1000, v % 1000);
                        loop {
                            reader.poll(&theirs);
                            // (With no gamepad open but those XInput reads there is only one to
                            // look for, about once a second: not 250 wakes a second for as long as
                            // the program runs.)
                            let open = reader.open.iter().any(|open| !open.left_out());
                            let asked = lock(&theirs).asked.elapsed();
                            std::thread::park_timeout(rest(open, asked));
                        }
                    }
                    Err(why) => lock(&theirs).failed = Some(why),
                }
            })
            .map_err(|e| format!("SDL's thread would not start: {e}"))?
            .thread()
            .clone();
        result.recv().map_err(|_| "SDL's thread stopped while starting".to_string())??;
        Ok(Sdl { shared, thread: Some(thread) })
    }

    /// Notes that the gamepads are asked for, and wakes the thread if it was resting long.
    fn asked(&self, shared: &mut Shared) {
        if shared.asked.elapsed() >= SELDOM_AFTER {
            self.wake();
        }
        shared.asked = Instant::now();
    }

    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.unpark();
        }
    }

    /// SDL would not start, and why: its gamepads are to be read another way.
    #[cfg_attr(test, allow(dead_code))]
    pub fn failed(&self) -> Option<String> {
        lock(&self.shared).failed.clone()
    }

    /// Adds to `out` every gamepad that is not one of XInput's, with its motion sensors and
    /// touchpad if it has either: the turning as its mean since the last read, the push
    /// furthest from the pad's weight since then.
    pub fn read(&mut self, out: &mut Vec<Connected>) {
        let mut shared = lock(&self.shared);
        shared.taken = Instant::now();
        self.asked(&mut shared);
        out.extend(shared.pads.iter_mut().map(Gathered::take));
    }

    /// The gamepads as they are now, without their motion and without taking it: for a read
    /// that is not the game's (a menu's, the window's controls), so the motion gathered since
    /// the game's last read stays for the game's next. Nor does it count as the host taking
    /// the gamepads: while only such reads come (the game held still), nothing gathers.
    #[cfg_attr(test, allow(dead_code))]
    pub fn peek(&self, out: &mut Vec<Connected>) {
        let mut shared = lock(&self.shared);
        self.asked(&mut shared);
        out.extend(shared.pads.iter().map(|g| Connected { pad: g.pad, kind: g.kind, name: g.name.clone(), motion: None }));
    }

    /// The game has started to hold still or goes on again: the motion gathered meanwhile is
    /// not for it. (Until it has read nothing for a while the thread goes on gathering, so a
    /// shake during a short hold would otherwise be the first thing the game reads after it.)
    pub fn forget_motion(&self) {
        lock(&self.shared).pads.iter_mut().for_each(Gathered::forget);
    }

    /// Runs the motors of these gamepads at `level` (0 is off, 1 the full buzz), but for the
    /// one `second` names, which runs at the level given with it (the second player's).
    pub fn rumble(&mut self, level: f32, second: Option<(&str, f32)>) {
        let mut shared = lock(&self.shared);
        shared.level = level.clamp(0.0, 1.0);
        shared.second = second.map(|(name, level)| (name.to_string(), level.clamp(0.0, 1.0)));
    }

    /// The gamepad the first player has in hand (none: the keyboard, a real Wii Remote), and how
    /// far (trackpad widths) the pointing thumb, or the pointer gliding on after it, went on it:
    /// a Steam Controller ticks under the thumb as it goes, and its grips play that player's
    /// remote.
    pub fn in_hand(&self, name: Option<&str>, travel: f32) {
        let mut shared = lock(&self.shared);
        if shared.first.as_deref() != name {
            shared.first = name.map(str::to_string);
        }
        shared.travel += travel;
    }

    /// Waits (a few milliseconds, at most a twentieth of a second) until the thread has given
    /// the motors the orders asked for last: before the program exits, as a pad goes on shaking
    /// when the order to stop never comes.
    #[cfg_attr(test, allow(dead_code))]
    pub fn wait_for_orders(&self) {
        let asked = {
            let shared = lock(&self.shared);
            // (None to stop. One not in the list yet can only be given the level there is now.)
            if shared.pads.is_empty() {
                return;
            }
            shared.orders
        };
        let until = Instant::now() + Duration::from_millis(50);
        // The poll under way may have read the level before it was asked for: the next one has not.
        while lock(&self.shared).orders < asked + 2 && Instant::now() < until {
            self.wake();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// One gamepad SDL has open.
struct Open {
    id: u32,
    pad: *mut Gamepad,
    kind: PadKind,
    /// Its name, made different from every other open gamepad's (a second pad of the same kind
    /// is called "… (2)"), so the second player's is known apart from the first player's.
    name: String,
    /// XInput's own: kept open so that it is not opened again at every look, and left out of
    /// what is read.
    xinputs: bool,
    /// A Wii Remote, which some systems show as a gamepad too: left out of what is read while
    /// remotes are read in their own reports (`crate::wiimote`), so that none counts twice.
    remote: bool,
    /// The sensors read, if it has them.
    gyro: Option<c_int>,
    accel: Option<c_int>,
    /// The touchpad whose finger points, if it has one: the first, but on a pad of Valve's with
    /// two (a Steam Controller's) the right one, under the thumb that points.
    touchpad: Option<c_int>,
    /// Valve's own (a Steam Controller, a Steam Deck's), whose right trackpad's click SDL gives
    /// as a button of its own.
    steam: bool,
    /// A Steam Controller of 2026's HID device, opened beside SDL's to drive its haptics
    /// ([`triton`]), and how many orders in a row it has refused; whether each trackpad (left,
    /// right) is clicked in, and whether that is still to be felt; and the ticks owed for the way
    /// the thumb or the pointer's glide went.
    haptics: Option<*mut HidDevice>,
    refused: u8,
    clicks: [bool; 2],
    clicked: [bool; 2],
    ticks: f32,
    /// Its grips playing the Wii Remote's speaker (`crate::pad_speaker`), one controller's at a
    /// time; and how to have them do so, while they may.
    speaker: Option<crate::pad_speaker::Player>,
    grips: Option<Grips>,
    /// The last rumble order given, and when; and whether it has a motor SDL can run (an order
    /// it refused is not given again).
    rumble: Option<((u16, u16), Instant)>,
    motor: bool,
}

/// A controller's grips that can play sound: where the controller is, whether at the full rate,
/// and how often starting them may still be tried, from when.
struct Grips {
    path: std::ffi::CString,
    full: bool,
    tries: u8,
    from: Instant,
}

/// Grips that refuse what they are sent are tried again after a while (the controller may only
/// have been out of reach), so many times in all.
const GRIPS_TRIES: u8 = 3;
const GRIPS_AGAIN: Duration = Duration::from_secs(5);
/// And haptics that refuse this many orders in a row are left to SDL's own rumble.
const HAPTICS_REFUSED: u8 = 5;

impl Open {
    /// It is not read here: something else reads it.
    fn left_out(&self) -> bool {
        self.xinputs || self.remote && crate::wiimote::reading()
    }

    /// Sends a report to its haptics, if it has them; false if the controller refused it.
    fn haptic(&self, api: &Api, report: &[u8]) -> bool {
        self.haptics.is_some_and(|device| unsafe { (api.hid_write)(device, report.as_ptr(), report.len()) } > 0)
    }

    /// Lets go of it, waiting for its speaker's thread where SDL itself ends next.
    fn close(mut self, api: &Api, last: bool) {
        if let Some(speaker) = self.speaker.take().filter(|_| last) {
            speaker.finish();
        }
        if let Some(device) = self.haptics {
            // (Its haptics stopped, should a tone be under way.)
            self.haptic(api, &triton::command(triton::BOTH, triton::OFF, 0));
            unsafe { (api.hid_close)(device) };
        }
        unsafe { (api.close_gamepad)(self.pad) };
    }
}

/// A Steam Controller of 2026's HID device, opened a second time beside SDL's for its haptics,
/// if `pad` is one.
fn open_haptics(api: &Api, pad: *mut Gamepad, vendor: u16, product: u16) -> Option<*mut HidDevice> {
    if vendor != triton::VALVE || !triton::PRODUCTS.contains(&product) {
        return None;
    }
    let path = unsafe { (api.get_gamepad_path)(pad) };
    if path.is_null() {
        return None;
    }
    let device = unsafe { (api.hid_open_path)(path) };
    (!device.is_null()).then_some(device)
}

/// SDL itself, on its thread.
struct Reader {
    api: Api,
    open: Vec<Open>,
    looked: Option<Instant>,
}

impl Drop for Reader {
    /// Lets go of the gamepads and shuts SDL down (on Linux only its gamepads: the window and the
    /// sound share the system's SDL). (The thread that reads them never ends, so this is for a
    /// reader that is started by hand, as the tests do.)
    fn drop(&mut self) {
        for open in self.open.drain(..) {
            open.close(&self.api, true);
        }
        #[cfg(any(windows, target_os = "macos"))]
        unsafe {
            (self.api.quit)()
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        sb4_sdl::quit(sb4_sdl::INIT_GAMEPAD);
    }
}

impl Reader {
    fn start(api: Api) -> Result<Reader, String> {
        // Before it starts: gamepads are read whichever window is in front (the input host
        // drops what is pressed while the game's is not), SDL catches no signals, and (on
        // Windows) its device watching for XInput and DirectInput runs on a thread of its own.
        // On macOS SDL's watching is done on this thread, by the calls to `poll`. (On Linux SDL
        // was started by the game's window, whose signals it catches: Ctrl+C and the system
        // asking the game to end close the window, which lets a save finish. A headless game has
        // no window and tells SDL to leave them alone, in its `main`.)
        #[cfg(any(windows, target_os = "macos"))]
        let hints = [
            (c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", c"1"),
            (c"SDL_NO_SIGNAL_HANDLERS", c"1"),
            // A Wii Remote is read in its own reports (`crate::wiimote`), never as SDL's gamepad.
            (c"SDL_JOYSTICK_HIDAPI_WII", c"0"),
            #[cfg(windows)]
            (c"SDL_JOYSTICK_THREAD", c"1"),
        ];
        #[cfg(not(any(windows, target_os = "macos")))]
        let hints = [(c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", c"1"), (c"SDL_JOYSTICK_HIDAPI_WII", c"0")];
        for (name, value) in hints {
            unsafe { (api.set_hint)(name.as_ptr(), value.as_ptr()) };
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            let _starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
            if !unsafe { (api.init)(INIT_GAMEPAD) } {
                return Err(format!("SDL would not start: {}", api.error()));
            }
        }
        // (One start at a time with the window's and the sound's: see `sb4_sdl::init`.)
        #[cfg(not(any(windows, target_os = "macos")))]
        sb4_sdl::init(sb4_sdl::INIT_GAMEPAD)?;
        // No events are taken from SDL: its gamepads are brought up to date at each poll, and
        // events left in its queue would only pile up.
        unsafe { (api.set_gamepad_events_enabled)(false) };
        unsafe { (api.set_joystick_events_enabled)(false) };
        Ok(Reader { api, open: Vec::new(), looked: None })
    }

    /// Opens the gamepads that have appeared and lets go of those that are gone.
    fn look(&mut self) {
        let api = &self.api;
        let (there, gone): (Vec<Open>, Vec<Open>) = self.open.drain(..).partition(|open| unsafe { (api.gamepad_connected)(open.pad) });
        self.open = there;
        for open in gone {
            if !open.xinputs {
                let _ = writeln!(std::io::stderr(), "[input] gamepad gone: {}", open.name);
            }
            open.close(api, false);
        }
        let mut count: c_int = 0;
        let ids = unsafe { (api.get_gamepads)(&mut count) };
        if ids.is_null() {
            return;
        }
        let listed = unsafe { std::slice::from_raw_parts(ids, count.max(0) as usize) }.to_vec();
        unsafe { (api.free)(ids.cast()) };
        for id in listed {
            if self.open.iter().any(|open| open.id == id) {
                continue;
            }
            let pad = unsafe { (api.open_gamepad)(id) };
            if pad.is_null() {
                continue;
            }
            let name = unsafe { (api.get_gamepad_name)(pad) };
            let name = if name.is_null() { String::new() } else { unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned() };
            let name = if name.trim().is_empty() { String::from("Gamepad") } else { name };
            let sdl_kind = unsafe { (api.get_gamepad_type)(pad) };
            // XInput's own: SDL reads it through XInput (and marks it so), or calls it an Xbox
            // pad. Only on Windows: elsewhere there is no XInput, and SDL reads every pad.
            let guid = unsafe { (api.get_gamepad_guid_for_id)(id) };
            let xinputs = cfg!(windows) && (guid.data[GUID_XINPUT.0] == GUID_XINPUT.1 || matches!(sdl_kind, kind::XBOX360 | kind::XBOXONE));
            // (The maker's and the product's numbers are in the GUID. The Wii U's Pro Controller
            // has one of the remote's product numbers, and is a gamepad.)
            let (vendor, product) = (u16::from_le_bytes([guid.data[4], guid.data[5]]), u16::from_le_bytes([guid.data[8], guid.data[9]]));
            let remote = vendor == crate::wiimote::protocol::VENDOR && crate::wiimote::protocol::PRODUCTS.contains(&product) && !name.contains("Pro Controller");
            // (By its numbers too: an SDL that reads the controller of 2026, as a system's own may,
            // need not have the kind yet.)
            let steam = sdl_kind == kind::STEAM || vendor == triton::VALVE && triton::PRODUCTS.contains(&product);
            let kind = match sdl_kind {
                _ if steam => PadKind::Steam,
                kind::PS3..=kind::PS5 => PadKind::PlayStation,
                kind::SWITCH_PRO..=kind::SWITCH_JOYCON_PAIR => PadKind::Switch,
                _ => PadKind::detect(Some(unsafe { (api.get_gamepad_vendor)(pad) }), &name),
            };
            let sensor = |kinds: [c_int; 3]| {
                let found = kinds.into_iter().find(|&which| unsafe { (api.gamepad_has_sensor)(pad, which) });
                found.filter(|&which| !xinputs && unsafe { (api.set_gamepad_sensor_enabled)(pad, which, true) })
            };
            let (gyro, accel) = (sensor(GYROS), sensor(ACCELS));
            let haptics = if xinputs { None } else { open_haptics(api, pad, vendor, product) };
            let path = unsafe { (api.get_gamepad_path)(pad) };
            // (On its cable and through its puck it takes sound at 8000 a second, over Bluetooth at
            // 4000.)
            let grips = (haptics.is_some() && !path.is_null())
                .then(|| Grips { path: unsafe { CStr::from_ptr(path) }.to_owned(), full: product != triton::BLUETOOTH, tries: GRIPS_TRIES, from: Instant::now() });
            let touchpads = if xinputs { 0 } else { unsafe { (api.get_num_gamepad_touchpads)(pad) } };
            let touchpad = match touchpads {
                ..=0 => None,
                2.. if steam => Some(1),
                _ => Some(0),
            };
            let taken = |name: &str| self.open.iter().any(|open| !open.xinputs && open.name == name);
            let name = crate::unique_name(&name, taken);
            // (XInput's own are said where XInput reads them.)
            if !xinputs {
                let pads = match touchpads {
                    ..=0 => None,
                    1 => Some("touchpad"),
                    _ if touchpad == Some(1) => Some("two trackpads, the right one pointing"),
                    _ => Some("touchpads"),
                };
                let senses = [(gyro.is_some(), "gyro"), (accel.is_some(), "accelerometer")];
                let haptic = haptics.map(|_| "trackpad haptics");
                let senses: Vec<&str> = senses.iter().filter(|(has, _)| *has).map(|(_, what)| *what).chain(pads).chain(haptic).collect();
                let with = if senses.is_empty() { String::new() } else { format!(", with {}", senses.join(", ")) };
                let _ = writeln!(std::io::stderr(), "[input] gamepad connected through SDL: {name} ({kind:?}{with})");
            }
            self.open.push(Open {
                id,
                pad,
                kind,
                name,
                xinputs,
                remote,
                gyro,
                accel,
                touchpad,
                steam,
                haptics,
                refused: 0,
                clicks: [false; 2],
                clicked: [false; 2],
                ticks: 0.0,
                speaker: None,
                grips,
                rumble: None,
                motor: true,
            });
        }
    }

    /// Reads every gamepad into `shared`, and gives the motors their orders.
    fn poll(&mut self, shared: &Mutex<Shared>) {
        if self.looked.is_none_or(|at| at.elapsed() >= LOOK) {
            self.looked = Some(Instant::now());
            self.look();
            // Steam's desktop controls for a Steam Controller are held back while the game is in
            // front (`crate::injected`).
            #[cfg(all(windows, not(test)))]
            crate::injected::set_steam_pad(self.open.iter().any(|open| open.steam && !open.left_out()));
        }
        let api = &self.api;
        unsafe { (api.update_gamepads)() };
        let (level, second, first, travel, reading) = {
            let mut shared = lock(shared);
            // While the game reads nothing (a menu open, the window behind another), nothing
            // gathers: a swing or a shake meanwhile is not the first thing it reads afterwards.
            let reading = shared.taken.elapsed() < STALE;
            shared.pads.retain(|gathered| self.open.iter().any(|open| open.id == gathered.id && !open.left_out()));
            for open in self.open.iter_mut().filter(|open| !open.left_out()) {
                let index = match shared.pads.iter().position(|gathered| gathered.id == open.id) {
                    Some(index) => index,
                    None => {
                        shared.pads.push(Gathered {
                            id: open.id,
                            name: open.name.clone(),
                            kind: open.kind,
                            pad: Pad::default(),
                            turned: [0.0; 3],
                            turns: 0,
                            last_turning: None,
                            jolt: None,
                            push: None,
                            touch: None,
                            senses: open.gyro.is_some() || open.accel.is_some() || open.touchpad.is_some(),
                            trackball: open.steam,
                        });
                        shared.pads.len() - 1
                    }
                };
                let gathered = &mut shared.pads[index];
                if !reading {
                    gathered.forget();
                }
                read(api, open, gathered);
            }
            let read = |level: f32| if reading { level } else { 0.0 };
            let travel = std::mem::take(&mut shared.travel);
            (read(shared.level), shared.second.clone().map(|(name, level)| (name, read(level))), shared.first.clone(), if reading { travel } else { 0.0 }, reading)
        };
        // One controller's grips play the remote's sounds and its motor, once the game plays on
        // it (the launcher, which only looks at the gamepads, has no use for them).
        let functions = crate::pad_speaker::HidFunctions { open_path: api.hid_open_path, write: api.hid_write, close: api.hid_close };
        for open in self.open.iter_mut().filter(|open| open.speaker.as_ref().is_some_and(crate::pad_speaker::Player::failed)) {
            open.speaker = None;
            if let Some(grips) = &mut open.grips {
                (grips.tries, grips.from) = (grips.tries - 1, Instant::now() + GRIPS_AGAIN);
                if grips.tries == 0 {
                    open.grips = None;
                    if unsafe { (api.gamepad_connected)(open.pad) } {
                        let _ = writeln!(std::io::stderr(), "[input] {}: its grips take no sound; its motors and the PC's speakers are used", open.name);
                    }
                }
            }
        }
        if reading && self.open.iter().all(|open| open.speaker.is_none()) {
            let next = self.open.iter_mut().filter(|open| !open.left_out()).find(|open| open.grips.as_ref().is_some_and(|grips| Instant::now() >= grips.from));
            if let Some((open, grips)) = next.and_then(|open| open.grips.as_ref().map(|grips| (grips.path.clone(), grips.full)).map(|grips| (open, grips))) {
                open.speaker = crate::pad_speaker::Player::start(grips.0, grips.1, functions);
                if open.speaker.is_none() {
                    open.grips = None;
                }
            }
        }
        // What is felt under the thumbs: a trackpad clicked in or let out, and the ticks, one a
        // poll at most. (Sent here, with nothing locked: a report through the puck takes 4 ms,
        // and the game's own thread reads the gamepads.)
        for open in self.open.iter_mut().filter(|open| !open.left_out() && open.haptics.is_some()) {
            for (clicked, side) in std::mem::take(&mut open.clicked).into_iter().zip([triton::LEFT, triton::RIGHT]) {
                if clicked && reading {
                    open.haptic(api, &triton::command(side, triton::TICK, triton::CLICK_DB));
                }
            }
            if first.as_ref() != Some(&open.name) {
                open.ticks = 0.0;
                continue;
            }
            open.ticks = (open.ticks + travel / triton::TICK_STEP).min(triton::TICKS_OWED);
            if open.ticks >= 1.0 {
                open.ticks -= 1.0;
                open.haptic(api, &triton::command(triton::RIGHT, triton::TICK, triton::TICK_DB));
            }
        }
        for open in self.open.iter_mut().filter(|open| !open.left_out() && open.motor) {
            let level = match &second {
                Some((name, level)) if *name == open.name => *level,
                _ => level,
            };
            // The controller whose grips play sound plays the motor there, as one steady wave
            // (`crate::pad_speaker`).
            if open.speaker.is_some() {
                crate::pad_speaker::set_rumble(level);
                continue;
            }
            // Another Steam Controller's haptics play it as a steady tone, each lasting a little
            // longer than the time to the next, and are stopped outright.
            if open.haptics.is_some() {
                let on = level > 0.0;
                let gain = (20.0 * level.max(1e-3).log10()).clamp(-30.0, 0.0) as i8;
                let order = if on { (gain as u8 as u16, 1) } else { (0, 0) };
                let due = match open.rumble {
                    None => on,
                    Some((given, at)) => given != order || on && at.elapsed() >= RUMBLE_AGAIN,
                };
                if due {
                    let sent = if on {
                        open.haptic(api, &triton::tone(triton::BOTH, gain, triton::RUMBLE_HZ, triton::RUMBLE_MS))
                    } else {
                        open.haptic(api, &triton::command(triton::BOTH, triton::OFF, 0))
                    };
                    open.rumble = Some((order, Instant::now()));
                    open.refused = if sent { 0 } else { open.refused + 1 };
                }
                if open.refused < HAPTICS_REFUSED {
                    continue;
                }
                // Refused time after time: its motors as SDL runs them, from now on.
                if let Some(device) = open.haptics.take() {
                    unsafe { (api.hid_close)(device) };
                }
                open.rumble = None;
            }
            // As on an Xbox pad: the Wii Remote's motor is a firm buzz, mostly high.
            let speed = |full: f32| (full * level) as u16;
            let order = (speed(12288.0), speed(49152.0));
            let due = match open.rumble {
                None => order != (0, 0),
                Some((given, at)) => given != order || order != (0, 0) && at.elapsed() >= RUMBLE_AGAIN,
            };
            if due {
                open.motor = unsafe { (api.rumble_gamepad)(open.pad, order.0, order.1, RUMBLE_MS) };
                open.rumble = Some((order, Instant::now()));
            }
        }
        // The controller whose grips play the remote's speaker plays that of the player who has it
        // in hand: lying on the desk, it plays neither.
        let speaker = self.open.iter().find(|open| open.speaker.is_some() && !open.left_out());
        crate::pad_speaker::set_remote(speaker.and_then(|open| match &second {
            Some((name, _)) if *name == open.name => Some(1),
            _ => (first.as_ref() == Some(&open.name)).then_some(0),
        }));
        lock(shared).orders += 1;
    }
}

/// Reads one gamepad's buttons, sticks, sensors and touchpad into what is gathered of it.
fn read(api: &Api, open: &mut Open, into: &mut Gathered) {
    for (to, from) in BUTTONS {
        into.pad.set_button(to, unsafe { (api.get_gamepad_button)(open.pad, from) });
    }
    into.pad.set_button(PadButton::RightPad, open.steam && unsafe { (api.get_gamepad_button)(open.pad, STEAM_RIGHT_PAD) });
    // A Steam Controller's trackpads click by how hard they are pressed, with the haptic's click
    // under the thumb as they go in and as they come out (see `triton`).
    if open.haptics.is_some() {
        for (index, button) in [PadButton::LeftPad, PadButton::RightPad].into_iter().enumerate() {
            let (mut down, mut pressure) = (false, 0f32);
            let (mut x, mut y) = (0f32, 0f32);
            let read = unsafe { (api.get_gamepad_touchpad_finger)(open.pad, index as c_int, 0, &mut down, &mut x, &mut y, &mut pressure) };
            let was = open.clicks[index];
            let now = read && down && triton::clicked(pressure, was);
            if now != was {
                (open.clicks[index], open.clicked[index]) = (now, true);
            }
            into.pad.set_button(button, now || into.pad.button(button));
        }
    }
    for (to, from, turned) in AXES {
        let value = unsafe { (api.get_gamepad_axis)(open.pad, from) } as f32 / 32767.0;
        into.pad.set_axis(to, if turned { -value } else { value }.clamp(-1.0, 1.0));
    }
    let sensor = |which: Option<c_int>| {
        let mut values = [0f32; 3];
        let which = which?;
        unsafe { (api.get_gamepad_sensor_data)(open.pad, which, values.as_mut_ptr(), 3) }.then_some(values)
    };
    if let Some(turning) = sensor(open.gyro) {
        into.turned = [0, 1, 2].map(|i| into.turned[i] + turning[i]);
        into.turns += 1;
    }
    if let Some(push) = sensor(open.accel).map(|a| a.map(|v| v / GRAVITY)) {
        into.push = Some(push);
        if into.jolt.is_none_or(|jolt| off_weight(push) > off_weight(jolt)) {
            into.jolt = Some(push);
        }
    }
    if let Some(touchpad) = open.touchpad {
        let (mut down, mut x, mut y) = (false, 0f32, 0f32);
        let read = unsafe { (api.get_gamepad_touchpad_finger)(open.pad, touchpad, 0, &mut down, &mut x, &mut y, std::ptr::null_mut()) };
        into.touch = (read && down).then_some([x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_reads_often_only_while_somebody_wants_a_gamepad_it_reads() {
        assert_eq!(rest(false, Duration::ZERO), POLL_IDLE);
        assert_eq!(rest(true, Duration::from_millis(17)), POLL);
        assert_eq!(rest(true, Duration::from_millis(200)), POLL_SELDOM, "the launcher behind the game");
        // The motors' orders, given again every so often, do not run out between two rests.
        assert!(RUMBLE_AGAIN + POLL_SELDOM < Duration::from_millis(RUMBLE_MS as u64));
    }

    #[test]
    fn with_no_gamepad_there_is_no_motors_stop_to_wait_for() {
        let sdl = Sdl { shared: Arc::new(Mutex::new(Shared::new(Vec::new(), Instant::now()))), thread: None };
        let since = Instant::now();
        sdl.wait_for_orders();
        assert!(since.elapsed() < Duration::from_millis(40));
    }

    fn gathered() -> Gathered {
        Gathered {
            id: 7,
            name: "Pad".into(),
            kind: PadKind::PlayStation,
            pad: Pad::default(),
            turned: [0.0; 3],
            turns: 0,
            last_turning: None,
            jolt: None,
            push: None,
            touch: None,
            senses: true, trackball: false,
        }
    }

    #[test]
    fn a_take_gives_the_mean_turn_and_the_hardest_push_since_the_last() {
        let mut g = gathered();
        (g.turned, g.turns) = ([0.3, -0.6, 0.0], 3);
        (g.jolt, g.push) = (Some([0.0, 3.0, 0.0]), Some([0.0, 1.0, 0.0]));
        let motion = g.take().motion.unwrap();
        assert_eq!((motion.gyro, motion.accel), (Some([0.1, -0.2, 0.0]), Some([0.0, 3.0, 0.0])));
        // Nothing read since: the last turning and the last push.
        let motion = g.take().motion.unwrap();
        assert_eq!((motion.gyro, motion.accel), (Some([0.1, -0.2, 0.0]), Some([0.0, 1.0, 0.0])));
        g.senses = false;
        assert_eq!(g.take().motion, None);
    }

    #[test]
    fn a_peek_sees_the_gamepads_and_leaves_their_motion_for_the_games_read() {
        let mut g = gathered();
        (g.turned, g.turns) = ([0.3, -0.6, 0.0], 3);
        g.jolt = Some([0.0, 3.0, 0.0]);
        g.pad.set_button(PadButton::South, true);
        let taken = Instant::now() - Duration::from_secs(5);
        let shared = Arc::new(Mutex::new(Shared::new(vec![g], taken)));
        let mut sdl = Sdl { shared: shared.clone(), thread: None };
        let mut out = Vec::new();
        sdl.peek(&mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].pad.button(PadButton::South) && out[0].motion.is_none());
        {
            let shared = lock(&shared);
            assert_eq!((shared.pads[0].turns, shared.pads[0].jolt), (3, Some([0.0, 3.0, 0.0])), "nothing is taken");
            assert_eq!(shared.taken, taken, "a peek is not the host taking the gamepads");
        }
        out.clear();
        sdl.read(&mut out);
        let motion = out[0].motion.unwrap();
        assert_eq!((motion.gyro, motion.accel), (Some([0.1, -0.2, 0.0]), Some([0.0, 3.0, 0.0])), "the game's read has it all");
    }

    #[test]
    fn a_shake_during_a_hold_does_not_reach_the_game_after_it() {
        let mut g = gathered();
        (g.turned, g.turns, g.last_turning) = ([0.3, -0.6, 0.0], 3, Some([0.1, 0.0, 0.0]));
        (g.jolt, g.push) = (Some([0.0, 3.0, 0.0]), Some([0.0, 1.0, 0.0]));
        let shared = Arc::new(Mutex::new(Shared::new(vec![g], Instant::now())));
        let mut sdl = Sdl { shared: shared.clone(), thread: None };
        sdl.forget_motion();
        let mut out = Vec::new();
        sdl.read(&mut out);
        // No turning since, and the pad's push as it is now, not the shake's.
        let motion = out[0].motion.unwrap();
        assert_eq!((motion.gyro, motion.accel), (None, Some([0.0, 1.0, 0.0])));
    }

    /// Starts SDL and reads the gamepads twice. Run by hand with SDL's library where it is
    /// looked for (`SDL3.dll` beside the test program on Windows; on macOS Homebrew's, or the
    /// one `SB4_SDL3_PATH` names): `cargo test -p sb4-input sdl -- --ignored --nocapture`. What
    /// it finds is printed.
    #[test]
    #[ignore = "needs SDL 3's library (SDL3.dll beside the test program on Windows)"]
    fn sdl_starts_and_reads_the_gamepads() {
        let mut sdl = Sdl::new().unwrap();
        for _ in 0..3 {
            std::thread::sleep(LOOK);
            let mut out = Vec::new();
            sdl.read(&mut out);
            for pad in &out {
                println!("read: {:?} {:?} {:?}", pad.name, pad.kind, pad.motion);
            }
            sdl.rumble(0.5, None);
        }
        sdl.rumble(0.0, None);
        std::thread::sleep(POLL * 4);
    }

    /// Loads SDL, starts it for gamepads, counts them, and shuts it down again, printing the
    /// version and the count (0 is fine). Run by hand, as the test above is.
    #[test]
    #[ignore = "needs SDL 3's library (SDL3.dll beside the test program on Windows)"]
    fn sdl_loads_counts_its_gamepads_and_quits() {
        let api = Api::load(None).unwrap();
        let v = api.version;
        println!("SDL {}.{}.{}", v / 1_000_000, v / 1000 % 1000, v % 1000);
        let mut reader = Reader::start(api).unwrap();
        reader.look();
        println!("{} gamepad(s)", reader.open.len());
    }

    /// Loads SDL's HID functions and lists every HID device, which shows that SDL's list is laid
    /// out as it is read here (each device has a path); then opens the first that lets itself
    /// be opened, waits a moment for a report from it and closes it. Nothing is sent to any
    /// device. Run by hand, as the tests above are; what it finds is printed.
    ///
    /// SDL lists game controllers only, which is all the game ever asks it for. Here, on
    /// Windows, it is told to list every HID device, so that there is something to list on a
    /// computer with no controller.
    #[test]
    #[ignore = "needs SDL 3's library (SDL3.dll beside the test program on Windows)"]
    fn sdl_lists_the_hid_devices_and_opens_one() {
        let hid = Hid::load().unwrap();
        println!("{} game controller(s) among the HID devices", hid.list(0).len());
        #[cfg(windows)]
        {
            let module = open_library(None).unwrap();
            let found = symbol(&module, "SDL_SetHint\0").unwrap();
            let set_hint: unsafe extern "C" fn(*const c_char, *const c_char) -> bool = unsafe { std::mem::transmute(found) };
            assert!(unsafe { set_hint(c"SDL_HIDAPI_ENUMERATE_ONLY_CONTROLLERS".as_ptr(), c"0".as_ptr()) });
        }
        let all = hid.list(0);
        println!("{} HID device(s)", all.len());
        for (path, product) in &all {
            let path = path.to_string_lossy();
            println!("  product {product:04x}, a path of {} characters starting {:?}", path.len(), path.chars().take(12).collect::<String>());
        }
        assert!(all.iter().all(|(path, _)| !path.as_bytes().is_empty()));
        let remotes = hid.list(crate::wiimote::protocol::VENDOR);
        println!("{} of Nintendo's", remotes.len());
        assert!(remotes.len() <= all.len());
        let opened = all.iter().find_map(|(path, product)| hid.open(path).map(|device| (device, *product)));
        match opened {
            Some((device, product)) => {
                let mut report = [0u8; 64];
                println!("opened product {product:04x}: read {:?}", hid.read(&device, &mut report, 20));
                hid.close(device);
            }
            None => println!("none of them lets itself be opened"),
        }
    }
}
