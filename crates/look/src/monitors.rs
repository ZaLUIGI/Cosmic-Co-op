//! The monitors attached to this computer and the display modes each one supports, so the
//! resolution list offers what the hardware can really show.

/// One display mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    /// The system's device name (`\\.\DISPLAY1`) now.
    pub device: String,
    /// What the system knows this very monitor by, stored in settings to find it again.
    pub id: String,
    /// A name for menus.
    pub label: String,
    pub primary: bool,
    /// The mode the desktop is using now.
    pub current: Mode,
    /// Every mode the monitor reports, without duplicates.
    pub modes: Vec<Mode>,
}

impl Monitor {
    /// Distinct resolutions, largest first.
    pub fn resolutions(&self) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for mode in &self.modes {
            if !out.contains(&(mode.width, mode.height)) {
                out.push((mode.width, mode.height));
            }
        }
        out.sort_by_key(|(w, h)| std::cmp::Reverse((*w as u64 * *h as u64, *w)));
        out
    }

    /// Refresh rates available at a resolution, highest first.
    pub fn refresh_rates(&self, width: u32, height: u32) -> Vec<u32> {
        let mut out: Vec<u32> = self
            .modes
            .iter()
            .filter(|m| m.width == width && m.height == height)
            .map(|m| m.refresh)
            .collect();
        out.sort_unstable_by(|a, b| b.cmp(a));
        out.dedup();
        out
    }
}

/// Resolutions offered when the system reports nothing useful.
const FALLBACK_RESOLUTIONS: [(u32, u32); 8] = [
    (5120, 1440),
    (3840, 2160),
    (3440, 1440),
    (2560, 1440),
    (2560, 1080),
    (1920, 1080),
    (1600, 900),
    (1280, 720),
];

fn fallback() -> Vec<Monitor> {
    vec![Monitor {
        device: String::new(),
        id: String::new(),
        label: "Primary monitor".into(),
        primary: true,
        current: Mode {
            width: 1920,
            height: 1080,
            refresh: 60,
        },
        modes: FALLBACK_RESOLUTIONS
            .iter()
            .map(|&(width, height)| Mode {
                width,
                height,
                refresh: 60,
            })
            .collect(),
    }]
}

/// Lists the attached monitors, primary first. Never empty.
pub fn enumerate() -> Vec<Monitor> {
    let mut monitors = platform::enumerate();
    monitors.retain(|m| !m.modes.is_empty());
    if monitors.is_empty() {
        return fallback();
    }
    monitors.sort_by_key(|m| !m.primary);
    for (i, monitor) in monitors.iter_mut().enumerate() {
        monitor.label = format!(
            "{}: {} ({}x{}{})",
            i + 1,
            monitor.label,
            monitor.current.width,
            monitor.current.height,
            if monitor.primary { ", primary" } else { "" }
        );
    }
    monitors
}

/// A display mode as the system lists it, with what the choice of a mode goes by (macOS lists
/// several modes of one size and refresh rate, which [`choose`] tells apart).
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listed {
    /// The size of the picture in pixels.
    pub width: u32,
    pub height: u32,
    /// The size the desktop has in this mode, in points. Fewer points than pixels is a scaled
    /// (Retina) mode.
    pub points: (u32, u32),
    /// The refresh rate in Hz, exactly as listed (59.94 is not 60); 60 where the system gives
    /// none, as it does for the built-in screens.
    pub hertz: f64,
    /// The system says the desktop may use the mode.
    pub usable: bool,
    /// The system's number for the mode, to tell it from the others.
    pub id: i32,
}

#[cfg(target_os = "macos")]
impl Listed {
    /// The refresh rate in whole hertz, as the settings and the lists count it.
    pub fn rate(&self) -> u32 {
        self.hertz.round() as u32
    }

    /// A scaled mode: its points are fewer than its pixels.
    pub fn scaled(&self) -> bool {
        self.points != (self.width, self.height)
    }

    /// The mode as the monitor lists hold it.
    pub fn mode(&self) -> Mode {
        Mode { width: self.width, height: self.height, refresh: self.rate() }
    }

    /// Both show the same pixels at the same whole refresh rate: switching from one to the other
    /// changes nothing the game can see.
    pub fn same_picture(&self, other: &Listed) -> bool {
        self.mode() == other.mode()
    }
}

/// Picks the mode that `width` x `height` pixels at `refresh` Hz means among `listed`: the index
/// of the best one, or `None` where no mode has that size and rate. A `refresh` of 0 means the
/// rate `current` (the desktop's, in whole hertz) as near as the size offers it, the higher one
/// where two are as near. Of the modes that fit, the one whose rate is exactly the one asked for
/// wins (60.00 over 59.94), then one the desktop may use, then one that is not scaled (its
/// points are its pixels), then the one the system lists first.
#[cfg(target_os = "macos")]
pub fn choose(listed: &[Listed], width: u32, height: u32, refresh: u32, current: u32) -> Option<usize> {
    let wanted = f64::from(if refresh == 0 { current } else { refresh });
    let milli = |hz: f64| (hz * 1000.0).round() as i64;
    listed
        .iter()
        .enumerate()
        .filter(|(_, m)| m.width == width && m.height == height && (refresh == 0 || m.rate() == refresh))
        .min_by_key(|(index, m)| (milli((m.hertz - wanted).abs()), std::cmp::Reverse(milli(m.hertz)), !m.usable, m.scaled(), *index))
        .map(|(index, _)| index)
}

#[cfg(target_os = "macos")]
pub use platform::{ModeHandle, desktop_mode, find_mode, list_modes, main_display, switch_mode};

#[cfg(windows)]
mod platform {
    use super::{Mode, Monitor};
    use windows_sys::Win32::Graphics::Gdi::{
        DEVMODEW, DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplaySettingsW,
    };

    const ATTACHED_TO_DESKTOP: u32 = 0x1;
    const PRIMARY_DEVICE: u32 = 0x4;
    const MIRRORING_DRIVER: u32 = 0x8;
    const CURRENT_SETTINGS: u32 = 0xFFFF_FFFF;
    /// The desktop's own mode, whatever mode a fullscreen game has put on the screen meanwhile.
    const REGISTRY_SETTINGS: u32 = 0xFFFF_FFFE;
    /// Asks for the monitor's device path as its id, in place of its driver's.
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

    fn wide_to_string(wide: &[u16]) -> String {
        let end = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
        String::from_utf16_lossy(&wide[..end])
    }

    fn mode_at(device: &[u16; 32], index: u32) -> Option<Mode> {
        // SAFETY: DEVMODEW is plain data; zeroed is a valid starting value, and `dmSize` tells
        // the system how much it may write.
        let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        // SAFETY: `device` is NUL-terminated (it comes from the system) and `dm` is a valid,
        // correctly sized out-parameter.
        let ok = unsafe { EnumDisplaySettingsW(device.as_ptr(), index, &mut dm) };
        (ok != 0).then(|| Mode {
            width: dm.dmPelsWidth,
            height: dm.dmPelsHeight,
            refresh: dm.dmDisplayFrequency,
        })
    }

    pub fn enumerate() -> Vec<Monitor> {
        let mut out = Vec::new();
        for adapter in 0..64u32 {
            // SAFETY: as for DEVMODEW above; `cb` carries the structure size.
            let mut dd: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
            dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            // SAFETY: a null device name asks for the adapter at `adapter`; `dd` is valid.
            if unsafe { EnumDisplayDevicesW(std::ptr::null(), adapter, &mut dd, 0) } == 0 {
                break;
            }
            if dd.StateFlags & ATTACHED_TO_DESKTOP == 0 || dd.StateFlags & MIRRORING_DRIVER != 0 {
                continue;
            }
            let saved = mode_at(&dd.DeviceName, REGISTRY_SETTINGS).filter(|m| m.width > 0 && m.height > 0 && m.refresh > 1);
            let Some(current) = saved.or_else(|| mode_at(&dd.DeviceName, CURRENT_SETTINGS)) else {
                continue;
            };

            let mut modes: Vec<Mode> = Vec::new();
            for index in 0..4096u32 {
                let Some(mode) = mode_at(&dd.DeviceName, index) else {
                    break;
                };
                if mode.width >= 640 && mode.height >= 480 && !modes.contains(&mode) {
                    modes.push(mode);
                }
            }
            if !modes.contains(&current) {
                modes.push(current);
            }

            // The monitor's own name, when the driver gives one.
            // SAFETY: as above; this time the adapter's device name selects its first monitor.
            let mut md: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
            md.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            // SAFETY: `dd.DeviceName` is a NUL-terminated string written by the system.
            let named = unsafe { EnumDisplayDevicesW(dd.DeviceName.as_ptr(), 0, &mut md, EDD_GET_DEVICE_INTERFACE_NAME) } != 0;
            let mut label = if named {
                wide_to_string(&md.DeviceString)
            } else {
                String::new()
            };
            if label.is_empty() {
                label = "Monitor".into();
            }

            out.push(Monitor {
                device: wide_to_string(&dd.DeviceName),
                id: if named { wide_to_string(&md.DeviceID) } else { String::new() },
                label,
                primary: dd.StateFlags & PRIMARY_DEVICE != 0,
                current,
                modes,
            });
        }
        out
    }
}

/// The displays through CoreGraphics. Sizes are in pixels, as the game window's are.
#[cfg(target_os = "macos")]
mod platform {
    use super::{Mode, Monitor};
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    use super::{Listed, choose};
    use objc2_core_foundation::{
        CFArray, CFDictionary, CFRetained, CFString, CFUUID, kCFBooleanTrue,
        kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks,
    };
    use objc2_core_graphics::{
        CGBeginDisplayConfiguration, CGCancelDisplayConfiguration, CGCompleteDisplayConfiguration, CGConfigureDisplayWithDisplayMode,
        CGConfigureOption, CGDisplayConfigRef, CGDirectDisplayID, CGDisplayCopyAllDisplayModes, CGDisplayCopyDisplayMode, CGDisplayIsBuiltin,
        CGDisplayMode, CGGetActiveDisplayList, CGMainDisplayID, kCGDisplayShowDuplicateLowResolutionModes,
    };
    use objc2_foundation::{NSNumber, NSString};
    use std::ffi::c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C-unwind" {
        /// The display's UUID, or null. (Declared in ColorSync, which CoreGraphics does not wrap.)
        fn CGDisplayCreateUUIDFromDisplayID(display: CGDirectDisplayID) -> *mut CFUUID;
    }

    /// The most displays asked for at once.
    const MOST: u32 = 32;

    /// What the choice of a mode goes by (see [`Listed`]) in the system's `mode`.
    fn listed_of(mode: &CGDisplayMode) -> Listed {
        let hertz = CGDisplayMode::refresh_rate(Some(mode));
        Listed {
            width: CGDisplayMode::pixel_width(Some(mode)) as u32,
            height: CGDisplayMode::pixel_height(Some(mode)) as u32,
            points: (CGDisplayMode::width(Some(mode)) as u32, CGDisplayMode::height(Some(mode)) as u32),
            hertz: if hertz.round() < 1.0 { 60.0 } else { hertz },
            usable: CGDisplayMode::is_usable_for_desktop_gui(Some(mode)),
            id: CGDisplayMode::io_display_mode_id(Some(mode)),
        }
    }

    /// The mode's size in pixels, with its refresh rate rounded to whole hertz (60 when the
    /// system gives none, as it does for the built-in screens).
    fn mode_of(mode: &CGDisplayMode) -> Mode {
        listed_of(mode).mode()
    }

    /// A display mode the system can switch a display to.
    #[derive(Clone)]
    pub struct ModeHandle {
        mode: CFRetained<CGDisplayMode>,
        /// What the mode is.
        pub listed: Listed,
    }

    // SAFETY: a display mode is an immutable CoreGraphics object, which the system lets any thread
    // use (the game switches the display from its window thread and gives the mode back when it
    // ends).
    unsafe impl Send for ModeHandle {}
    // SAFETY: as above.
    unsafe impl Sync for ModeHandle {}

    impl ModeHandle {
        fn new(mode: CFRetained<CGDisplayMode>) -> ModeHandle {
            ModeHandle { listed: listed_of(&mode), mode }
        }
    }

    /// Every mode the system lists for the display, with the low-resolution duplicates of the
    /// scaled ones that it hides unless asked.
    fn all_modes(display: CGDirectDisplayID) -> Option<CFRetained<CFArray>> {
        // SAFETY: both are constants of the system's, valid for the whole program.
        let (mut key, mut value) = unsafe {
            (
                kCGDisplayShowDuplicateLowResolutionModes as *const CFString as *const c_void,
                kCFBooleanTrue.map_or(std::ptr::null(), |yes| yes as *const _ as *const c_void),
            )
        };
        // SAFETY: one key and one value, both CoreFoundation objects that live for the whole
        // program, and the standard callbacks for such objects.
        let options = unsafe {
            CFDictionary::new(None, &mut key, &mut value, 1, &raw const kCFTypeDictionaryKeyCallBacks, &raw const kCFTypeDictionaryValueCallBacks)
        };
        // SAFETY: the options are what the call takes, or none.
        unsafe { CGDisplayCopyAllDisplayModes(display, options.as_deref()) }
    }

    /// Every mode of the display, with the Retina ones that the system lists as duplicates of
    /// the scaled ones (they differ in pixels), each once.
    fn modes_of(display: CGDirectDisplayID) -> Vec<Mode> {
        let mut modes = Vec::new();
        for mode in list_modes(display) {
            let mode = mode.listed.mode();
            if mode.width > 0 && mode.height > 0 && !modes.contains(&mode) {
                modes.push(mode);
            }
        }
        modes
    }

    /// Every mode the system lists for the display, in its order, as handles to switch by.
    pub fn list_modes(display: CGDirectDisplayID) -> Vec<ModeHandle> {
        let Some(listed) = all_modes(display) else { return Vec::new() };
        let mut modes = Vec::new();
        for index in 0..listed.count() {
            // SAFETY: the array holds `CGDisplayMode`s, which it keeps alive.
            let found = unsafe { listed.value_at_index(index) } as *const CGDisplayMode as *mut CGDisplayMode;
            let Some(found) = std::ptr::NonNull::new(found) else { continue };
            // SAFETY: not null (the index is in range); the handle takes a reference of its own.
            modes.push(ModeHandle::new(unsafe { CFRetained::retain(found) }));
        }
        modes
    }

    /// The main display's id, listed or not (a display that is asleep is not in the monitor list,
    /// but has its modes).
    pub fn main_display() -> CGDirectDisplayID {
        CGMainDisplayID()
    }

    /// The mode the display is in now.
    pub fn desktop_mode(display: CGDirectDisplayID) -> Option<ModeHandle> {
        CGDisplayCopyDisplayMode(display).map(ModeHandle::new)
    }

    /// The mode that `width` x `height` pixels at `refresh` Hz (0 is the display's rate now)
    /// means on the display (see [`choose`]), or `None` where it lists none.
    pub fn find_mode(display: CGDirectDisplayID, width: u32, height: u32, refresh: u32) -> Option<ModeHandle> {
        let now = desktop_mode(display)?;
        let mut modes = list_modes(display);
        let listed: Vec<Listed> = modes.iter().map(|m| m.listed).collect();
        choose(&listed, width, height, refresh, now.listed.rate()).map(|index| modes.swap_remove(index))
    }

    /// Switches the display to `mode` for this program only: the system puts the display's
    /// mode back when the program ends, however it ends. Whether it was switched.
    pub fn switch_mode(display: CGDirectDisplayID, mode: &ModeHandle) -> bool {
        let mut config: CGDisplayConfigRef = std::ptr::null_mut();
        // SAFETY: `config` is where the system puts the configuration it starts.
        if unsafe { CGBeginDisplayConfiguration(&mut config) }.0 != 0 {
            return false;
        }
        // SAFETY: `config` was just started, and the mode is one the system listed.
        if unsafe { CGConfigureDisplayWithDisplayMode(config, display, Some(&mode.mode), None) }.0 != 0 {
            // SAFETY: `config` is the one started above, and is let go here.
            unsafe { CGCancelDisplayConfiguration(config) };
            return false;
        }
        // SAFETY: `config` is the one started above; completing it lets it go.
        unsafe { CGCompleteDisplayConfiguration(config, CGConfigureOption::ForAppOnly) }.0 == 0
    }

    /// The display's UUID as text, or nothing.
    fn uuid_of(display: CGDirectDisplayID) -> String {
        // SAFETY: the call returns a new reference or null.
        let uuid = unsafe { CGDisplayCreateUUIDFromDisplayID(display) };
        let Some(uuid) = std::ptr::NonNull::new(uuid) else { return String::new() };
        // SAFETY: the reference is ours (the call "creates" it), to be released as it drops.
        let uuid: CFRetained<CFUUID> = unsafe { CFRetained::from_raw(uuid) };
        CFUUID::new_string(None, Some(&uuid)).map(|text| text.to_string()).unwrap_or_default()
    }

    /// The screens' names as the main thread last read them, for the threads that cannot.
    static NAMES: std::sync::Mutex<Vec<(CGDirectDisplayID, String)>> = std::sync::Mutex::new(Vec::new());

    /// The names the system gives the screens, by display. AppKit is read on the main thread
    /// only; elsewhere these are the names it gave last, so a menu shows the same names
    /// whichever thread lists the monitors.
    fn screen_names() -> Vec<(CGDirectDisplayID, String)> {
        let mut kept = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(main) = MainThreadMarker::new() {
            let key = NSString::from_str("NSScreenNumber");
            let screens = NSScreen::screens(main);
            *kept = (0..screens.count())
                .filter_map(|index| {
                    let screen = screens.objectAtIndex(index);
                    let number = screen.deviceDescription().objectForKey(&key)?.downcast::<NSNumber>().ok()?;
                    Some((number.unsignedIntValue(), screen.localizedName().to_string()))
                })
                .collect();
        }
        kept.clone()
    }

    pub fn enumerate() -> Vec<Monitor> {
        let mut ids = [0 as CGDirectDisplayID; MOST as usize];
        let mut count = 0u32;
        // SAFETY: `ids` has room for `MOST` displays, and `count` is where the number goes.
        let failed = unsafe { CGGetActiveDisplayList(MOST, ids.as_mut_ptr(), &mut count) }.0 != 0;
        if failed {
            return Vec::new();
        }
        let main = CGMainDisplayID();
        let names = screen_names();
        let mut out = Vec::new();
        for (n, &display) in ids[..(count as usize).min(ids.len())].iter().enumerate() {
            let Some(current) = CGDisplayCopyDisplayMode(display).map(|mode| mode_of(&mode)) else { continue };
            let mut modes = modes_of(display);
            if !modes.contains(&current) {
                modes.push(current);
            }
            let label = match names.iter().find(|(id, _)| *id == display) {
                Some((_, name)) => name.clone(),
                None if CGDisplayIsBuiltin(display) => "Built-in display".to_string(),
                None => format!("Display {}", n + 1),
            };
            out.push(Monitor { device: display.to_string(), id: uuid_of(display), label, primary: display == main, current, modes });
        }
        out
    }
}

/// Linux: reads the monitors through SDL, for [`enumerate`] to give from now on (from any
/// thread). Only on the main thread, with SDL's video started (`sb4_sdl::init`): the game's
/// window reads them as it opens and as they change, the launcher as it starts.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn read_through_sdl() -> Result<(), String> {
    platform::read()
}

/// Linux: SDL's id, for this run, of the monitor whose device name is `device`.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn sdl_display(device: &str) -> Option<u32> {
    platform::sdl_display(device)
}

/// Linux: the monitors are SDL's, read on the main thread (see [`read_through_sdl`]). Each is
/// known by its name (the monitor's own where the system says it, else its connector's), made
/// different from the others' (a second of the same is "… (2)"); SDL keeps no id for a monitor
/// from one run to the next, so the settings find it again by its name and, among several of the
/// same, its place on the desktop (see `identities`).
#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::{Mode, Monitor};
    use std::sync::Mutex;

    /// The monitors last read, with SDL's id for each.
    static KNOWN: Mutex<Vec<(u32, Monitor)>> = Mutex::new(Vec::new());

    pub fn enumerate() -> Vec<Monitor> {
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(_, m)| m.clone()).collect()
    }

    pub fn sdl_display(device: &str) -> Option<u32> {
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(_, m)| m.device == device).map(|(id, _)| *id)
    }

    /// A screen's name without the plug it is on, which some desktops put at its end
    /// ("Maker Model (DP-1)"): it stays the same one on another.
    fn without_plug(name: &str) -> &str {
        let plug = |text: &str| text.rsplit_once('-').is_some_and(|(kind, n)| kind.starts_with(|c: char| c.is_ascii_alphabetic()) && !kind.contains(' ') && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        match name.strip_suffix(')').and_then(|name| name.rsplit_once(" (")) {
            Some((name, inside)) if plug(inside) => name,
            _ => name,
        }
    }

    /// What each of `screens` (its name, and where it is on the desktop) is known by from one run
    /// to the next: its name, which on Wayland has the maker, the model and mostly the serial
    /// number in it, and for one of several of the same name, which of them it is by their
    /// places, from the left and then from the top. (SDL's own order has the primary one first,
    /// which may be another tomorrow.)
    pub(super) fn identities(screens: &[(&str, (i32, i32))]) -> Vec<String> {
        let screens: Vec<_> = screens.iter().map(|&(name, place)| (without_plug(name), place)).collect();
        let nth = |name: &str, place| screens.iter().filter(|(n, p)| *n == name && *p < place).count() + 1;
        screens.iter().map(|&(name, place)| format!("{name} #{}", nth(name, place))).collect()
    }

    fn name_of(screen: &sb4_sdl::Screen) -> &str {
        match screen.name.trim() {
            "" => "Monitor",
            name => name,
        }
    }

    pub fn read() -> Result<(), String> {
        let screens = sb4_sdl::screens()?;
        let ids = identities(&screens.iter().map(|s| (name_of(s), (s.bounds.x, s.bounds.y))).collect::<Vec<_>>());
        let mut known: Vec<(u32, Monitor)> = Vec::new();
        for (screen, id) in screens.iter().zip(ids) {
            let mode = |m: &sb4_sdl::DisplayMode| {
                let (width, height) = m.pixels();
                Mode { width, height, refresh: m.hertz().unwrap_or(60) }
            };
            let Some(current) = screen.desktop.as_ref().or(screen.current.as_ref()).map(mode) else { continue };
            let mut modes: Vec<Mode> = Vec::new();
            for m in screen.modes.iter().map(mode) {
                if m.width >= 640 && m.height >= 480 && !modes.contains(&m) {
                    modes.push(m);
                }
            }
            if !modes.contains(&current) {
                modes.push(current);
            }
            let name = name_of(screen).to_string();
            let mut device = name.clone();
            let mut n = 1;
            while known.iter().any(|(_, m)| m.device == device) {
                n += 1;
                device = format!("{name} ({n})");
            }
            known.push((screen.id, Monitor { device, id, label: name, primary: screen.primary, current, modes }));
        }
        *KNOWN.lock().unwrap_or_else(|e| e.into_inner()) = known;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Monitor {
        let m = |width, height, refresh| Mode {
            width,
            height,
            refresh,
        };
        Monitor {
            device: r"\\.\DISPLAY1".into(),
            id: "test".into(),
            label: "Test".into(),
            primary: true,
            current: m(2560, 1440, 144),
            modes: vec![
                m(1920, 1080, 60),
                m(2560, 1440, 60),
                m(2560, 1440, 144),
                m(1920, 1080, 144),
                m(3440, 1440, 100),
                m(2560, 1440, 120),
            ],
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn monitors_of_the_same_name_are_told_apart_by_their_places() {
        let ids = |screens: &[(&str, (i32, i32))]| platform::identities(screens);
        assert_eq!(ids(&[("Dell", (1920, 0)), ("Dell", (0, 0)), ("LG", (3840, 0))]), ["Dell #2", "Dell #1", "LG #1"]);
        // On whichever plug it is.
        assert_eq!(ids(&[("F27 0x01 (DP-1)", (0, 0))]), ids(&[("F27 0x01 (HDMI-A-2)", (0, 0))]));
        assert_eq!(ids(&[("TV (Living room)", (0, 0))]), ["TV (Living room) #1"]);
        // Whichever of them is the primary one, which SDL lists first.
        assert_eq!(ids(&[("Dell", (0, 0)), ("LG", (3840, 0)), ("Dell", (1920, 0))]), ["Dell #1", "LG #1", "Dell #2"]);
    }

    #[test]
    fn resolutions_are_unique_and_largest_first() {
        assert_eq!(
            sample().resolutions(),
            vec![(3440, 1440), (2560, 1440), (1920, 1080)]
        );
    }

    #[test]
    fn refresh_rates_belong_to_the_resolution() {
        assert_eq!(sample().refresh_rates(2560, 1440), vec![144, 120, 60]);
        assert_eq!(sample().refresh_rates(3440, 1440), vec![100]);
        assert!(sample().refresh_rates(800, 600).is_empty());
    }

    /// On this Mac: a monitor or more, one of them the primary, whose modes are in pixels and
    /// include the one the desktop uses.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_displays_of_this_mac_are_listed_in_pixels() {
        // A screen that sleeps is not active, and is not listed: then there is nothing to check.
        if objc2_core_graphics::CGDisplayIsAsleep(objc2_core_graphics::CGMainDisplayID()) {
            eprintln!("the main display is asleep: no display is active to list");
            return;
        }
        let monitors = platform::enumerate();
        assert!(!monitors.is_empty());
        assert_eq!(monitors.iter().filter(|m| m.primary).count(), 1, "{monitors:?}");
        for monitor in &monitors {
            assert!(monitor.device.parse::<u32>().is_ok(), "{monitor:?}");
            assert!(monitor.modes.contains(&monitor.current), "{monitor:?}");
            assert!(monitor.modes.iter().all(|m| m.width > 0 && m.height > 0 && m.refresh > 0), "{monitor:?}");
            assert!(!monitor.label.is_empty());
        }
        println!("{monitors:#?}");
    }

    /// A mode as a ProMotion MacBook lists them: a size at 120, 60, 59.94, 50, 48 and 47.95 Hz.
    #[cfg(target_os = "macos")]
    fn promotion(width: u32, height: u32, points: (u32, u32), first_id: i32) -> Vec<Listed> {
        [120.0, 60.0, 59.94, 50.0, 48.0, 47.95]
            .iter()
            .enumerate()
            .map(|(i, &hertz)| Listed { width, height, points, hertz, usable: true, id: first_id + i as i32 })
            .collect()
    }

    #[cfg(target_os = "macos")]
    fn picked(listed: &[Listed], width: u32, height: u32, refresh: u32, current: u32) -> Option<(i32, f64)> {
        choose(listed, width, height, refresh, current).map(|i| (listed[i].id, listed[i].hertz))
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mode_is_chosen_by_its_pixels_and_its_rate() {
        let mut listed = promotion(3024, 1986, (1512, 993), 0);
        listed.extend(promotion(1920, 1200, (1920, 1200), 10));
        assert_eq!(picked(&listed, 1920, 1200, 120, 120), Some((10, 120.0)));
        assert_eq!(picked(&listed, 1920, 1200, 50, 120), Some((13, 50.0)));
        // The size is the pixels', not the points': the 1512 x 993 points are no resolution.
        assert_eq!(picked(&listed, 1512, 993, 120, 120), None);
        assert_eq!(picked(&listed, 3024, 1986, 120, 120), Some((0, 120.0)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_rate_asked_for_wins_over_the_one_that_rounds_to_it() {
        let listed = promotion(1920, 1200, (1920, 1200), 0);
        assert_eq!(picked(&listed, 1920, 1200, 60, 120), Some((1, 60.0)));
        assert_eq!(picked(&listed, 1920, 1200, 48, 120), Some((4, 48.0)));
        // Where only the NTSC rate is listed, it is the 60 Hz mode.
        let ntsc: Vec<Listed> = listed.iter().copied().filter(|m| m.hertz != 60.0).collect();
        assert_eq!(picked(&ntsc, 1920, 1200, 60, 120), Some((2, 59.94)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_rate_the_size_lacks_is_no_match() {
        let listed = promotion(1920, 1200, (1920, 1200), 0);
        assert_eq!(picked(&listed, 1920, 1200, 144, 120), None);
        assert_eq!(picked(&listed, 1920, 1200, 30, 120), None);
        assert_eq!(picked(&[], 1920, 1200, 0, 60), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn of_two_modes_alike_the_one_that_is_not_scaled_wins() {
        // The panel's own size, listed as a scaled mode first and as a 1:1 one after it.
        let mut listed = promotion(3024, 1986, (1512, 993), 0);
        listed.extend(promotion(3024, 1986, (3024, 1986), 10));
        assert_eq!(picked(&listed, 3024, 1986, 120, 120), Some((10, 120.0)));
        assert_eq!(picked(&listed, 3024, 1986, 60, 120), Some((11, 60.0)));
        // Without the 1:1 mode, the scaled one is the only match.
        assert_eq!(picked(&listed[..6], 3024, 1986, 60, 120), Some((1, 60.0)));
        // A mode the desktop may not use comes after one it may, scaled or not.
        listed[6].usable = false;
        assert_eq!(picked(&listed, 3024, 1986, 120, 120), Some((0, 120.0)));
        // The first listed wins where nothing else tells two apart.
        let twins = [listed[7], Listed { id: 99, ..listed[7] }];
        assert_eq!(picked(&twins, 3024, 1986, 60, 120), Some((11, 60.0)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_rate_left_open_is_the_one_the_desktop_has_or_the_nearest() {
        let listed = promotion(1920, 1200, (1920, 1200), 0);
        assert_eq!(picked(&listed, 1920, 1200, 0, 120), Some((0, 120.0)));
        assert_eq!(picked(&listed, 1920, 1200, 0, 60), Some((1, 60.0)));
        // A size with 60 Hz only, on a desktop at 120: the nearest.
        let slow: Vec<Listed> = listed.iter().copied().filter(|m| m.rate() == 60 || m.rate() == 48).collect();
        assert_eq!(picked(&slow, 1920, 1200, 0, 120), Some((1, 60.0)));
        // Two as near as each other (90 of 60 and 120): the higher.
        let two = [Listed { hertz: 60.0, ..listed[0] }, Listed { hertz: 120.0, id: 7, ..listed[0] }];
        assert_eq!(picked(&two, 1920, 1200, 0, 90), Some((7, 120.0)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mode_with_no_rate_listed_is_a_60_hz_one() {
        let unlisted = Listed { width: 1920, height: 1200, points: (1920, 1200), hertz: 60.0, usable: true, id: 5 };
        assert_eq!(unlisted.mode(), Mode { width: 1920, height: 1200, refresh: 60 });
        assert_eq!(picked(&[unlisted], 1920, 1200, 60, 60), Some((5, 60.0)));
        assert!(!unlisted.scaled());
        assert!(Listed { points: (960, 600), ..unlisted }.scaled());
    }

    /// On this Mac: the desktop's own mode of the main display is chosen by its own size and rate
    /// from what the display lists (the display is not switched).
    #[cfg(target_os = "macos")]
    #[test]
    fn the_desktop_mode_of_the_main_display_is_found_by_its_own_size_and_rate() {
        let display = main_display();
        let now = desktop_mode(display).expect("the display has a mode");
        let found = find_mode(display, now.listed.width, now.listed.height, now.listed.rate()).expect("the desktop's own mode is listed");
        assert!(found.listed.same_picture(&now.listed), "{:?} {:?}", found.listed, now.listed);
        let modes = platform::enumerate().into_iter().find(|m| m.device == display.to_string()).map(|m| m.modes);
        // (A display that is asleep is not in the monitor list.)
        if let Some(modes) = modes {
            assert!(list_modes(display).iter().all(|m| modes.contains(&m.listed.mode())));
        }
    }

    #[test]
    fn there_is_always_a_monitor_with_modes() {
        let monitors = enumerate();
        assert!(!monitors.is_empty());
        assert!(monitors.iter().all(|m| !m.modes.is_empty()));
        assert!(monitors.iter().enumerate().all(|(i, m)| m.id.is_empty() || !monitors[..i].iter().any(|other| other.id == m.id)), "{monitors:?}");
        assert!(monitors[0].primary || monitors.iter().all(|m| !m.primary));
        assert!(!fallback()[0].resolutions().is_empty());
    }
}
