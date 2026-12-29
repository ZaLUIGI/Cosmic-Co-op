//! What the system says of a screen's HDR: whether it can, whether it is on, how bright it shows
//! ordinary (SDR) windows while it is, and how bright the screen itself says it gets. The
//! launcher's and the game's HDR settings read it: HDR output needs it on, "automatic" paper
//! white is the SDR brightness, so the game's interface is as bright as the desktop's, and
//! "automatic" max brightness is the screen's own peak (from its EDID, or from Windows' HDR
//! Calibration app where it was run).
//!
//! macOS gives no nits. A Mac's HDR is EDR (extended dynamic range): the picture's brightness is
//! a multiple of the white of the Mac's own windows, which follows the brightness setting, and
//! the screen says how many times that it reaches. Those numbers become nits as [`edr_screen`]
//! says, so that the settings, which are in nits, mean the same on both.

/// A screen's HDR state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// The screen can show HDR.
    pub capable: bool,
    /// HDR is on for it in Windows' display settings. A Mac's screen that can show HDR always has
    /// it on.
    pub on: bool,
    /// How bright Windows shows SDR white on it while HDR is on, in nits ("SDR content
    /// brightness" in the display settings). On a Mac, [`EDR_WHITE`].
    pub sdr_white: Option<f32>,
    /// The brightest the screen says it shows a small part of the picture, and the whole of it,
    /// in nits, where it says.
    pub peak: Option<f32>,
    pub full_frame: Option<f32>,
}

/// The state of the screen whose device name is `device` (`\\.\DISPLAY1` on Windows, the
/// display's number on macOS; empty: the primary screen). `None` where the system does not say.
///
/// On macOS only the main thread can ask AppKit: other threads are given what the main thread
/// last read (see [`refresh`]), and nothing before it has read.
pub fn screen(device: &str) -> Option<Screen> {
    platform::screen(device)
}

/// Reads the screens now, for the threads that cannot ask (see [`screen`]). The game's window
/// calls it about once a second, on the main thread; elsewhere it does nothing.
pub fn refresh() {
    platform::refresh();
}

/// The program shows an EDR picture from now (its swapchain is HDR), or no longer. A Mac raises
/// a screen's headroom above 1 only for a program that shows one, so until then a screen is taken
/// at the most it can reach (see [`edr_screen_unasked`]): the launcher, which never shows one,
/// and the game in SDR. Nothing elsewhere.
pub fn set_showing_edr(showing: bool) {
    #[cfg(target_os = "macos")]
    platform::set_showing_edr(showing);
    #[cfg(not(target_os = "macos"))]
    let _ = showing;
}

/// Whether a Mac's screen is still to be taken as not asked for EDR: while the program shows no
/// EDR picture (`showing_for` is `None`), and for [`UNASKED_FOR`] after it begins to, unless the
/// screen has said more than 1 since (`said_more`). A screen that still says 1 after that has no
/// room above white at its brightness.
#[cfg(any(target_os = "macos", test))]
fn unasked(showing_for: Option<std::time::Duration>, said_more: bool) -> bool {
    showing_for.is_none_or(|showing_for| !said_more && showing_for < UNASKED_FOR)
}

/// How long a screen that says 1 is given to show more once the program shows EDR on it.
#[cfg(any(target_os = "macos", test))]
const UNASKED_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// How many times the white of a Mac's own windows each of its screens can reach, as the screen
/// numbered `device` says: its most (`maximumPotentialExtendedDynamicRangeColorComponentValue`)
/// and what it reaches now (`maximumExtendedDynamicRangeColorComponentValue`). For tools that
/// show what the system said.
#[cfg(target_os = "macos")]
pub fn edr_headroom(device: &str) -> Option<(f32, f32)> {
    platform::headroom(device)
}

/// What a Mac says of a screen, in the nits the settings use. EDR has no nits: 1 is the white of
/// the Mac's own windows, [`EDR_WHITE`] here (HDR's reference white, which is also what paper
/// white and the world's white are when nothing else is chosen), so automatic paper white shows
/// the game's interface as bright as the Mac's own windows. The screen's peak is that white
/// times the headroom it reaches now, `current`: past it the screen shows nothing more, and it
/// falls as the brightness setting goes up. `potential` (the most, at the lowest brightness)
/// only says whether the screen can show HDR at all: it cannot at 1, and then the peak is the
/// white, so that a picture moved onto it is not cut off. The headroom is kept to
/// eighths, down, so that a brightness that is changing, or following the room's light, does
/// not set the picture's tone again at every step.
///
/// A screen that says it reaches 1 now is taken at that: its brightness leaves no room above the
/// white. Only a screen the system has not been asked for a picture on yet says 1 as well; for
/// that one see [`edr_screen_unasked`].
pub fn edr_screen(potential: f64, current: f64) -> Screen {
    let headroom = |v: f64| if v.is_finite() { v.max(1.0) } else { 1.0 };
    let (potential, current) = (headroom(potential), headroom(current));
    if potential < 1.0 + EDR_LEAST {
        // The picture goes up to white and no further, as the screen shows it.
        return Screen { capable: false, on: false, sdr_white: Some(EDR_WHITE), peak: Some(EDR_WHITE), full_frame: None };
    }
    let reaches = current.min(potential);
    let reaches = (reaches * 8.0).floor() / 8.0;
    Screen { capable: true, on: true, sdr_white: Some(EDR_WHITE), peak: Some(EDR_WHITE * reaches as f32), full_frame: None }
}

/// [`edr_screen`] for a screen with no EDR picture on it yet: the system raises its headroom only
/// once something asks for EDR, so until then it says 1 whatever it can reach. It is taken at its
/// potential, which is also what the game's first picture is made for.
pub fn edr_screen_unasked(potential: f64) -> Screen {
    edr_screen(potential, potential)
}

/// The nits a Mac's own white is: 1 in EDR's units (see [`edr_screen`]).
pub const EDR_WHITE: f32 = sb4_settings::HDR_REFERENCE_WHITE;

/// How far above 1 a headroom has to be for the screen to count as showing HDR.
const EDR_LEAST: f64 = 0.01;

/// [`screen`], asked at most once a second: for pages that are drawn every frame.
pub fn cached(device: &str) -> Option<Screen> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LAST: Mutex<Option<(String, Instant, Option<Screen>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    match &*last {
        Some((asked, at, state)) if asked == device && at.elapsed() < Duration::from_secs(1) => *state,
        _ => {
            let state = screen(device);
            *last = Some((device.to_string(), Instant::now(), state));
            state
        }
    }
}

/// Words for under the HDR switch: why the picture is not in HDR, if it would not be.
pub fn why_not(screen: Option<Screen>) -> Option<&'static str> {
    match screen {
        None if cfg!(windows) => Some("Windows does not say whether this screen can show HDR."),
        None if cfg!(target_os = "macos") => Some("macOS does not say whether this screen can show HDR."),
        None => Some("Linux does not say whether this screen can show HDR: the picture is HDR where the desktop offers it (KDE Plasma 6 on Wayland, gamescope), else SDR."),
        Some(Screen { capable: false, .. }) if cfg!(target_os = "macos") => {
            Some("This screen cannot show HDR. If it is an external screen that can, turn on High Dynamic Range for it in System Settings, under Displays.")
        }
        Some(Screen { capable: false, .. }) => Some("This screen cannot show HDR."),
        Some(Screen { on: false, .. }) if cfg!(target_os = "macos") => Some("HDR is off for this screen: turn it on in System Settings, under Displays."),
        Some(Screen { on: false, .. }) => Some("HDR is off for this screen: turn it on in Windows' display settings."),
        Some(_) => None,
    }
}

#[cfg(windows)]
mod platform {
    use super::Screen;

    // The display configuration API's structures, as `wingdi.h` lays them out.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Luid {
        low: u32,
        high: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rational {
        numerator: u32,
        denominator: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct PathSource {
        adapter: Luid,
        id: u32,
        mode_index: u32,
        status: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct PathTarget {
        adapter: Luid,
        id: u32,
        mode_index: u32,
        technology: u32,
        rotation: u32,
        scaling: u32,
        refresh: Rational,
        scan_line_ordering: u32,
        available: i32,
        status: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Path {
        source: PathSource,
        target: PathTarget,
        flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Header {
        kind: u32,
        size: u32,
        adapter: Luid,
        id: u32,
    }

    #[repr(C)]
    struct SourceName {
        header: Header,
        gdi_name: [u16; 32],
    }

    /// Asks for what `info`'s header says; `info` is a structure that starts with its header.
    fn ask<T>(info: &mut T) -> bool {
        // SAFETY: the header at the start of `info` gives what is asked and the size of the
        // whole structure, which is what the system fills in.
        unsafe { DisplayConfigGetDeviceInfo((info as *mut T).cast::<Header>()) == 0 }
    }

    #[repr(C)]
    #[derive(Default)]
    struct AdvancedColor {
        header: Header,
        /// Bit 0: supported; bit 1: enabled; bit 3: forced off.
        value: u32,
        encoding: u32,
        bits: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct SdrWhite {
        header: Header,
        /// In thousandths of 80 nits.
        level: u32,
    }

    /// Windows 11 24H2 and later: what the screen shows now. (The older question's "enabled"
    /// is also true of an SDR screen with automatic colour management there.)
    #[repr(C)]
    #[derive(Default)]
    struct AdvancedColor2 {
        header: Header,
        /// Bit 4: the screen can show HDR; bit 5: the user turned it on.
        value: u32,
        encoding: u32,
        bits: u32,
        /// 0: SDR; 1: wide colour; 2: HDR.
        mode: u32,
    }

    const ONLY_ACTIVE_PATHS: u32 = 2;
    const GET_SOURCE_NAME: u32 = 1;
    const GET_ADVANCED_COLOR_INFO: u32 = 9;
    const GET_SDR_WHITE_LEVEL: u32 = 11;
    const GET_ADVANCED_COLOR_INFO_2: u32 = 15;
    const ERROR_INSUFFICIENT_BUFFER: i32 = 122;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDisplayConfigBufferSizes(flags: u32, paths: *mut u32, modes: *mut u32) -> i32;
        fn QueryDisplayConfig(flags: u32, paths: *mut u32, path_array: *mut Path, modes: *mut u32, mode_array: *mut [u64; 8], topology: *mut u32) -> i32;
        fn DisplayConfigGetDeviceInfo(header: *mut Header) -> i32;
        fn MonitorFromPoint(x: i64, flags: u32) -> isize;
        fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
    }

    #[repr(C)]
    struct MonitorInfo {
        size: u32,
        monitor: [i32; 4],
        work: [i32; 4],
        flags: u32,
        device: [u16; 32],
    }

    /// The primary screen's device name.
    fn primary() -> Option<String> {
        const PRIMARY: u32 = 1;
        // SAFETY: a point packed as the call takes it; the structure says its own size.
        let monitor = unsafe { MonitorFromPoint(0, PRIMARY) };
        let mut info = MonitorInfo { size: std::mem::size_of::<MonitorInfo>() as u32, monitor: [0; 4], work: [0; 4], flags: 0, device: [0; 32] };
        if monitor == 0 || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return None;
        }
        let end = info.device.iter().position(|&c| c == 0).unwrap_or(info.device.len());
        Some(String::from_utf16_lossy(&info.device[..end]))
    }

    /// DXGI, asked by hand (its COM interfaces' methods by their places in their tables): the
    /// brightness a screen's output says, by the screen's device name.
    mod dxgi {
        use std::ffi::c_void;

        #[repr(C)]
        struct Guid(u32, u16, u16, [u8; 8]);
        const FACTORY1: Guid = Guid(0x770a_ae78, 0xf26f, 0x4dba, [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87]);
        const OUTPUT6: Guid = Guid(0x0683_46e8, 0xaaec, 0x4b84, [0xad, 0xd7, 0x13, 0x7f, 0x51, 0x3f, 0x77, 0xa1]);

        #[link(name = "dxgi", kind = "raw-dylib")]
        unsafe extern "system" {
            fn CreateDXGIFactory1(id: *const Guid, factory: *mut *mut c_void) -> i32;
        }

        /// `DXGI_OUTPUT_DESC1`.
        #[repr(C)]
        struct OutputDesc1 {
            device_name: [u16; 32],
            desktop: [i32; 4],
            attached: i32,
            rotation: u32,
            monitor: isize,
            bits: u32,
            color_space: u32,
            primaries: [f32; 8],
            min_luminance: f32,
            max_luminance: f32,
            max_full_frame_luminance: f32,
        }

        /// A COM object, released when dropped.
        struct Com(*mut c_void);

        impl Com {
            /// Method `index` of the object's table.
            unsafe fn method<F: Copy>(&self, index: usize) -> F {
                // SAFETY: the caller names a method by its place and gives its type.
                unsafe {
                    let table = *(self.0 as *const *const *const c_void);
                    std::mem::transmute_copy(&*table.add(index))
                }
            }

            /// `child` with the result of a method that hands one out.
            unsafe fn child(&self, index: usize, n: u32) -> Option<Com> {
                let f: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = unsafe { self.method(index) };
                let mut out = std::ptr::null_mut();
                (unsafe { f(self.0, n, &mut out) } >= 0 && !out.is_null()).then(|| Com(out))
            }
        }

        impl Drop for Com {
            fn drop(&mut self) {
                // SAFETY: IUnknown::Release, the third method of every COM object.
                unsafe {
                    let release: unsafe extern "system" fn(*mut c_void) -> u32 = self.method(2);
                    release(self.0);
                }
            }
        }

        /// The peak and full-screen brightness, in nits, of the output named `device`.
        pub fn brightness(device: &str) -> Option<(f32, f32)> {
            let mut factory = std::ptr::null_mut();
            // SAFETY: a valid interface id and out-parameter.
            if unsafe { CreateDXGIFactory1(&FACTORY1, &mut factory) } < 0 || factory.is_null() {
                return None;
            }
            let factory = Com(factory);
            for a in 0..16 {
                // IDXGIFactory1::EnumAdapters1, IDXGIAdapter::EnumOutputs.
                let Some(adapter) = (unsafe { factory.child(12, a) }) else { break };
                for o in 0..16 {
                    let Some(output) = (unsafe { adapter.child(7, o) }) else { break };
                    // IUnknown::QueryInterface for IDXGIOutput6, then its GetDesc1.
                    let query: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 = unsafe { output.method(0) };
                    let mut six = std::ptr::null_mut();
                    if unsafe { query(output.0, &OUTPUT6, &mut six) } < 0 || six.is_null() {
                        continue;
                    }
                    let six = Com(six);
                    let get: unsafe extern "system" fn(*mut c_void, *mut OutputDesc1) -> i32 = unsafe { six.method(27) };
                    // SAFETY: plain data the call fills in.
                    let mut desc: OutputDesc1 = unsafe { std::mem::zeroed() };
                    if unsafe { get(six.0, &mut desc) } < 0 {
                        continue;
                    }
                    let end = desc.device_name.iter().position(|&c| c == 0).unwrap_or(32);
                    if String::from_utf16_lossy(&desc.device_name[..end]).eq_ignore_ascii_case(device) {
                        return Some((desc.max_luminance, desc.max_full_frame_luminance));
                    }
                }
            }
            None
        }
    }

    /// A screen's own brightness, as it says it, in nits: `None` where it says nothing that
    /// can be so (no number, or less than 100 or more than 10,000 nits).
    fn said(nits: f32) -> Option<f32> {
        (nits.is_finite() && (100.0..=10_000.0).contains(&nits)).then_some(nits)
    }

    /// A mode entry is 64 bytes, aligned as its 64-bit fields are; they are only made room
    /// for, not read.
    type Mode = [u64; 8];

    fn paths() -> Option<Vec<Path>> {
        for _ in 0..3 {
            let (mut path_count, mut mode_count) = (0u32, 0u32);
            // SAFETY: both are valid out-parameters.
            if unsafe { GetDisplayConfigBufferSizes(ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) } != 0 {
                return None;
            }
            let mut paths = vec![Path::default(); path_count as usize];
            let mut modes: Vec<Mode> = vec![[0; 8]; mode_count as usize];
            // SAFETY: the arrays hold as many entries as the counts say.
            let result = unsafe {
                QueryDisplayConfig(ONLY_ACTIVE_PATHS, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), std::ptr::null_mut())
            };
            match result {
                0 => {
                    paths.truncate(path_count as usize);
                    return Some(paths);
                }
                // A screen was plugged in between the two calls: ask again.
                ERROR_INSUFFICIENT_BUFFER => continue,
                _ => return None,
            }
        }
        None
    }

    fn source_name(path: &Path) -> Option<String> {
        let mut name = SourceName {
            header: Header { kind: GET_SOURCE_NAME, size: std::mem::size_of::<SourceName>() as u32, adapter: path.source.adapter, id: path.source.id },
            gdi_name: [0; 32],
        };
        if !ask(&mut name) {
            return None;
        }
        let end = name.gdi_name.iter().position(|&c| c == 0).unwrap_or(name.gdi_name.len());
        Some(String::from_utf16_lossy(&name.gdi_name[..end]))
    }

    pub fn refresh() {}

    pub fn screen(device: &str) -> Option<Screen> {
        let device = if device.is_empty() { primary()? } else { device.to_string() };
        let paths = paths()?;
        let path = paths.iter().find(|p| source_name(p).is_some_and(|name| name.eq_ignore_ascii_case(&device)))?;
        let header = |kind: u32, size: usize| Header { kind, size: size as u32, adapter: path.target.adapter, id: path.target.id };
        // What the screen shows now, asked the newer way first.
        let mut color2 = AdvancedColor2 { header: header(GET_ADVANCED_COLOR_INFO_2, std::mem::size_of::<AdvancedColor2>()), ..Default::default() };
        let (capable, on) = if ask(&mut color2) {
            (color2.value >> 4 & 1 != 0, color2.mode == 2)
        } else {
            let mut color = AdvancedColor { header: header(GET_ADVANCED_COLOR_INFO, std::mem::size_of::<AdvancedColor>()), ..Default::default() };
            if !ask(&mut color) {
                return None;
            }
            (color.value & 1 != 0, color.value & 2 != 0 && color.value & 8 == 0)
        };
        let mut white = SdrWhite { header: header(GET_SDR_WHITE_LEVEL, std::mem::size_of::<SdrWhite>()), ..Default::default() };
        let sdr_white = (on && ask(&mut white) && white.level > 0).then(|| white.level as f32 / 1000.0 * 80.0);
        let (peak, full_frame) = dxgi::brightness(&device).map_or((None, None), |(peak, full)| (said(peak), said(full)));
        Some(Screen { capable, on, sdr_white, peak, full_frame })
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Screen, edr_screen, edr_screen_unasked, unasked};
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    use objc2_foundation::{NSNumber, NSString};
    use std::sync::Mutex;
    use std::time::Instant;

    /// What one screen said: its display number (the monitor list's `device`), the most it
    /// reaches and what it reaches now, and whether it is still taken as not asked for EDR (see
    /// [`unasked`]).

    #[derive(Clone, Copy)]
    struct Reading {
        display: u32,
        potential: f64,
        current: f64,
        unasked: bool,
    }

    /// Each screen that has said more than 1 since the program began to show EDR.
    static SEEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

    /// Since when the program has shown an EDR picture, if it does.
    static SHOWING: Mutex<Option<Instant>> = Mutex::new(None);

    pub fn set_showing_edr(showing: bool) {
        let mut since = SHOWING.lock().unwrap_or_else(|e| e.into_inner());
        match showing {
            true => *since = since.or(Some(Instant::now())),
            false => {
                *since = None;
                // What the screens said while they were shown EDR no longer holds.
                SEEN.lock().unwrap_or_else(|e| e.into_inner()).clear();
            }
        }
    }

    /// What the main thread last read, the primary screen (the one with the menu bar) first.
    static READ: Mutex<Vec<Reading>> = Mutex::new(Vec::new());

    /// Reads every screen. AppKit answers on the main thread only.
    fn read(main: MainThreadMarker) -> Vec<Reading> {
        let key = NSString::from_str("NSScreenNumber");
        let screens = NSScreen::screens(main);
        (0..screens.count())
            .filter_map(|index| {
                let screen = screens.objectAtIndex(index);
                let number = screen.deviceDescription().objectForKey(&key)?.downcast::<NSNumber>().ok()?;
                let display = number.unsignedIntValue();
                let potential = screen.maximumPotentialExtendedDynamicRangeColorComponentValue();
                let current = screen.maximumExtendedDynamicRangeColorComponentValue();
                let showing_for = SHOWING.lock().unwrap_or_else(|e| e.into_inner()).map(|since| since.elapsed());
                let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
                if showing_for.is_some() && current > 1.0 + super::EDR_LEAST && !seen.contains(&display) {
                    seen.push(display);
                }
                let unasked = unasked(showing_for, seen.contains(&display));
                Some(Reading { display, potential, current, unasked })
            })
            .collect()
    }

    pub fn refresh() {
        if let Some(main) = MainThreadMarker::new() {
            *READ.lock().unwrap_or_else(|e| e.into_inner()) = read(main);
        }
    }

    /// The reading of the screen numbered `device` (empty: the primary one).
    fn reading(device: &str) -> Option<Reading> {
        refresh();
        let read = READ.lock().unwrap_or_else(|e| e.into_inner());
        match device {
            "" => read.first().copied(),
            _ => device.parse::<u32>().ok().and_then(|display| read.iter().find(|r| r.display == display).copied()),
        }
    }

    pub fn screen(device: &str) -> Option<Screen> {
        reading(device).map(|r| if r.unasked { edr_screen_unasked(r.potential) } else { edr_screen(r.potential, r.current) })
    }

    pub fn headroom(device: &str) -> Option<(f32, f32)> {
        reading(device).map(|r| (r.potential as f32, r.current as f32))
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub fn screen(_device: &str) -> Option<super::Screen> {
        None
    }

    pub fn refresh() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The launcher and the game in SDR show a Mac's screen no EDR, so it is taken at its most;
    /// the game in HDR is told what the screen reaches now, once the screen has had the time to
    /// raise it.
    #[test]
    fn a_macs_screen_is_taken_at_its_most_until_the_game_shows_it_edr() {
        let s = std::time::Duration::from_secs;
        assert!(unasked(None, false) && unasked(None, true));
        assert!(unasked(Some(s(2)), false), "the screen is still raising its headroom");
        assert!(!unasked(Some(s(2)), true), "it has said more than 1");
        assert!(!unasked(Some(s(11)), false), "it says 1 at its brightness");
    }

    #[test]
    fn the_reason_names_what_is_missing() {
        assert!(why_not(None).is_some());
        let screen = |capable, on| Screen { capable, on, sdr_white: None, peak: None, full_frame: None };
        assert!(why_not(Some(screen(false, false))).unwrap().contains("cannot"));
        assert!(why_not(Some(screen(true, false))).unwrap().contains(if cfg!(target_os = "macos") { "System Settings" } else { "Windows" }));
        assert_eq!(why_not(Some(Screen { sdr_white: Some(240.0), ..screen(true, true) })), None);
    }

    #[test]
    fn a_macs_headroom_is_said_in_nits_of_its_own_white() {
        // A screen that reaches 3.2 times the white of its windows now (of 16 at most): its white
        // is the reference white, its peak 3.2 times that, kept to eighths down.
        let screen = edr_screen(16.0, 3.2);
        assert_eq!((screen.capable, screen.on, screen.sdr_white, screen.full_frame), (true, true, Some(203.0), None));
        assert_eq!(screen.peak, Some(203.0 * 3.125));
        // The headroom a screen has to the eighth is as it says.
        assert_eq!(edr_screen(16.0, 2.5).peak, Some(203.0 * 2.5));
        // A step of the brightness within an eighth does not change what is said.
        assert_eq!(edr_screen(16.0, 2.51), edr_screen(16.0, 2.60));
        assert_ne!(edr_screen(16.0, 2.51), edr_screen(16.0, 2.75));
        // Never more than the screen can reach. A screen that says 1 now has no room above its
        // white, unless nothing has asked it for EDR yet.
        assert_eq!(edr_screen(2.0, 5.0).peak, Some(203.0 * 2.0));
        assert_eq!(edr_screen(16.0, 1.0).peak, Some(203.0));
        assert_eq!(edr_screen_unasked(16.0).peak, Some(203.0 * 16.0));
        assert!(!edr_screen_unasked(1.0).capable);
        // A screen that cannot show HDR says white is as bright as its picture gets.
        for (potential, current) in [(1.0, 1.0), (1.0, 1.0), (0.0, 0.0), (f64::NAN, f64::NAN), (1.005, 1.0)] {
            let screen = edr_screen(potential, current);
            assert_eq!((screen.capable, screen.on, screen.sdr_white, screen.peak), (false, false, Some(203.0), Some(203.0)), "{potential} {current}");
        }
        // A reading that is not a number is no headroom.
        assert_eq!(edr_screen(f64::INFINITY, f64::NAN).capable, false);
        // The numbers mean in the settings what they do on Windows: automatic paper white is white,
        // and automatic max brightness the peak.
        let display = sb4_settings::DisplaySettings::default();
        assert_eq!(display.paper_white(screen.sdr_white), 203.0);
        assert_eq!(display.max_brightness(edr_screen(16.0, 4.0).peak), 812.0);
        assert!(why_not(Some(edr_screen(16.0, 4.0))).is_none());
        assert!(why_not(Some(edr_screen(1.0, 1.0))).is_some());
    }

    /// Whatever the machine has, asking must not fail, and a screen that is on says how bright.
    #[test]
    fn asking_the_system_is_safe() {
        if let Some(screen) = screen("") {
            assert!(!screen.on || screen.capable);
            if let Some(nits) = screen.sdr_white {
                assert!((40.0..=1000.0).contains(&nits), "{nits}");
            }
            for nits in [screen.peak, screen.full_frame].into_iter().flatten() {
                assert!((100.0..=10_000.0).contains(&nits), "{nits}");
            }
        }
        assert_eq!(screen(r"\\.\NO-SUCH-DISPLAY"), None);
    }
}

