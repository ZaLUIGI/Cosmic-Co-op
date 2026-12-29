//! Where the game's window goes: the monitor the settings name, and the window mode.
//!
//! Monitors are numbered the way the launcher lists them (display adapters in the system's
//! order, the primary first), and found by what the system knows the monitor itself by, since
//! both the numbers and the device names (`\\.\DISPLAY2`) can change when one is plugged in.

use sb4_settings::DisplaySettings;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CDS_FULLSCREEN, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DISPLAY_DEVICEW, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT,
    DM_PELSWIDTH, ENUM_CURRENT_SETTINGS, ENUM_REGISTRY_SETTINGS, EnumDisplayDevicesW, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
};
use windows_sys::core::BOOL;

const ATTACHED_TO_DESKTOP: u32 = 0x1;
const PRIMARY_DEVICE: u32 = 0x4;
const MIRRORING_DRIVER: u32 = 0x8;
/// Asks for the monitor's device path as its id, as the launcher does.
const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

/// A monitor's device name (NUL-terminated), its whole area and its work area (without the
/// taskbar), in desktop pixels.
#[derive(Clone)]
pub struct Monitor {
    pub device: [u16; 32],
    pub area: RECT,
    pub work: RECT,
}

/// Fullscreen's monitor and the mode it asked for, while the window is fullscreen; and whether
/// that mode is in effect now (it is put back while the game is in the background).
static FULLSCREEN: Mutex<Option<(Monitor, DevMode, bool)>> = Mutex::new(None);

/// `f` with [`FULLSCREEN`], held no longer than that: a change of mode hands the window its messages
/// before it is done, and what they are answered by asks for it too.
fn with_fullscreen<T>(f: impl FnOnce(&mut Option<(Monitor, DevMode, bool)>) -> T) -> T {
    f(&mut FULLSCREEN.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A display mode to ask for.
#[derive(Clone, Copy, PartialEq, Eq)]
struct DevMode {
    width: u32,
    height: u32,
    refresh: u32,
}

/// Attached monitors' device names in the launcher's order: adapters as the system lists them,
/// the primary first; with each, whether it is the primary one, and its own id.
fn device_names() -> Vec<([u16; 32], bool, String)> {
    let mut out = Vec::new();
    for adapter in 0..64u32 {
        // SAFETY: DISPLAY_DEVICEW is plain data; `cb` tells the system its size.
        let mut dd: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        // SAFETY: a null device asks for the adapter at `adapter`; `dd` is a valid out-parameter.
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), adapter, &mut dd, 0) } == 0 {
            break;
        }
        if dd.StateFlags & ATTACHED_TO_DESKTOP != 0 && dd.StateFlags & MIRRORING_DRIVER == 0 {
            // SAFETY: as above; the adapter's name asks for its first monitor.
            let mut md: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
            md.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            let known = unsafe { EnumDisplayDevicesW(dd.DeviceName.as_ptr(), 0, &mut md, EDD_GET_DEVICE_INTERFACE_NAME) } != 0;
            out.push((dd.DeviceName, dd.StateFlags & PRIMARY_DEVICE != 0, if known { name(&md.DeviceID) } else { String::new() }));
        }
    }
    out.sort_by_key(|&(_, primary, _)| !primary);
    out
}

fn name(device: &[u16]) -> String {
    let end = device.iter().position(|&c| c == 0).unwrap_or(device.len());
    String::from_utf16_lossy(&device[..end])
}

unsafe extern "system" fn collect(monitor: HMONITOR, _dc: HDC, _clip: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `Vec` passed by `monitors` below, alive for the whole enumeration.
    let list = unsafe { &mut *(data as *mut Vec<Monitor>) };
    // SAFETY: MONITORINFOEXW is plain data; `cbSize` says which form is passed.
    let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `monitor` comes from the enumeration; `info` is the size `cbSize` says.
    if unsafe { GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) } != 0 {
        list.push(Monitor { device: info.szDevice, area: info.monitorInfo.rcMonitor, work: info.monitorInfo.rcWork });
    }
    1
}

/// Every monitor's area, as the desktop has them now.
fn monitors() -> Vec<Monitor> {
    let mut list: Vec<Monitor> = Vec::new();
    // SAFETY: the callback only touches `list`, which outlives the call.
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(collect), &mut list as *mut Vec<Monitor> as LPARAM) };
    list
}

/// A monitor's device name (`\\\\.\\DISPLAY1`).
pub fn device_name(monitor: &Monitor) -> String {
    name(&monitor.device)
}

/// The monitor the settings mean (see [`DisplaySettings::choose_monitor`]), else the primary one.
pub fn chosen_monitor(display: &DisplaySettings) -> Option<Monitor> {
    let names: Vec<([u16; 32], String, String)> = device_names().into_iter().map(|(device, _, id)| (device, name(&device), id)).collect();
    let known: Vec<(&str, &str)> = names.iter().map(|(_, name, id)| (id.as_str(), name.as_str())).collect();
    let device = names.get(display.choose_monitor(&known)).map(|(device, ..)| *device);
    let all = monitors();
    device
        .and_then(|device| all.iter().find(|m| name(&m.device) == name(&device)).cloned())
        .or_else(|| all.iter().find(|m| m.area.left == 0 && m.area.top == 0).cloned())
        .or_else(|| all.first().cloned())
}

/// The monitor the window `hwnd` is on, or on most of.
pub fn monitor_of(hwnd: HWND) -> Option<Monitor> {
    let mut list: Vec<Monitor> = Vec::new();
    // SAFETY: `collect` only reads the monitor it is given, which is the system's own, and
    // touches `list`, which outlives the call.
    unsafe { collect(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), std::ptr::null_mut(), std::ptr::null_mut(), &mut list as *mut Vec<Monitor> as LPARAM) };
    list.pop()
}

/// The monitor's refresh rate in Hz, as it is set now; `None` if the system does not say.
pub fn refresh_rate(monitor: &Monitor) -> Option<u32> {
    current_mode(&monitor.device).map(|m| m.refresh).filter(|&hz| hz > 1)
}

/// The mode `device` is in now.
fn current_mode(device: &[u16; 32]) -> Option<DevMode> {
    mode_of(device, ENUM_CURRENT_SETTINGS)
}

/// The mode the desktop has on `device`, whatever fullscreen has put there meanwhile.
fn desktop_mode(device: &[u16; 32]) -> Option<DevMode> {
    mode_of(device, ENUM_REGISTRY_SETTINGS).filter(|m| m.refresh > 1)
}

fn mode_of(device: &[u16; 32], which: u32) -> Option<DevMode> {
    // SAFETY: DEVMODEW is plain data; `dmSize` tells the system its size.
    let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
    dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    // SAFETY: `device` is NUL-terminated (from the system); `dm` is a valid out-parameter.
    let ok = unsafe { EnumDisplaySettingsW(device.as_ptr(), which, &mut dm) } != 0;
    ok.then_some(DevMode { width: dm.dmPelsWidth, height: dm.dmPelsHeight, refresh: dm.dmDisplayFrequency })
}

/// Switches `device` to `mode`; whether it took it. CDS_FULLSCREEN makes the change temporary:
/// the system puts the desktop's mode back when the process ends, however it ends.
fn set_mode(device: &[u16; 32], mode: DevMode) -> bool {
    // SAFETY: as in `refresh_rate`.
    let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
    dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    dm.dmPelsWidth = mode.width;
    dm.dmPelsHeight = mode.height;
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
    if mode.refresh != 0 {
        dm.dmDisplayFrequency = mode.refresh;
        dm.dmFields |= DM_DISPLAYFREQUENCY;
    }
    // SAFETY: `device` is NUL-terminated and `dm` is filled in as its fields say.
    let result = unsafe { ChangeDisplaySettingsExW(device.as_ptr(), &dm, std::ptr::null_mut(), CDS_FULLSCREEN, std::ptr::null()) };
    result == DISP_CHANGE_SUCCESSFUL
}

/// Puts the desktop's own mode back on `device`.
fn reset_mode(device: &[u16; 32]) {
    // SAFETY: `device` is NUL-terminated; a null mode means "the desktop's saved mode".
    unsafe { ChangeDisplaySettingsExW(device.as_ptr(), std::ptr::null(), std::ptr::null_mut(), 0, std::ptr::null()) };
}

/// `monitor`'s area now (after a mode change).
fn area_now(monitor: &Monitor) -> Option<RECT> {
    monitors().into_iter().find(|m| name(&m.device) == name(&monitor.device)).map(|m| m.area)
}

/// For fullscreen: switches `monitor` to the settings' resolution and refresh rate (the
/// desktop's, if they say none) and returns its area afterwards. `None` if the monitor would not
/// take the mode (then nothing changed). A mode the monitor is in already is left as it is:
/// switching to it would black the screen out for nothing, at the start and at every return
/// from the background.
pub fn enter_fullscreen(monitor: &Monitor, display: &DisplaySettings) -> Option<RECT> {
    let current = current_mode(&monitor.device);
    let mut mode = DevMode { width: display.width, height: display.height, refresh: display.refresh_rate };
    // (With a mode of the game's own on the screen, the desktop's is the one saved.)
    let own = with_fullscreen(|state| state.as_ref().is_some_and(|(on, _, in_effect)| *in_effect && name(&on.device) == name(&monitor.device)));
    if mode.refresh == 0
        && let Some(desktop) = desktop_mode(&monitor.device).filter(|_| own).or(current)
    {
        mode.refresh = desktop.refresh;
    }
    if current == Some(mode) {
        return Some(monitor.area);
    }
    // A refresh rate the settings left open that the new resolution lacks: the system's choice.
    let taken = set_mode(&monitor.device, mode)
        || (display.refresh_rate == 0 && {
            mode.refresh = 0;
            set_mode(&monitor.device, mode)
        });
    if !taken {
        eprintln!("[window] {} would not switch to {}x{}: using borderless", name(&monitor.device), mode.width, mode.height);
        return None;
    }
    with_fullscreen(|state| *state = Some((monitor.clone(), mode, true)));
    sb4_input::steam::display_mode_taken(true);
    area_now(monitor)
}

/// For a game started fullscreen, its monitor or mode changed in the settings menu: switches
/// `monitor` to the settings' mode, the desktop's mode going back first on the monitor left
/// (see [`enter_fullscreen`]). `None` if the monitor would not take the mode; on the same
/// monitor, the mode before stays then.
pub fn switch_fullscreen(monitor: &Monitor, display: &DisplaySettings) -> Option<RECT> {
    let moved = with_fullscreen(|state| state.as_ref().is_some_and(|(on, ..)| name(&on.device) != name(&monitor.device)));
    if moved {
        leave_fullscreen();
    }
    enter_fullscreen(monitor, display)
}

/// While fullscreen: the desktop's mode back when the game goes to the background (`false`),
/// fullscreen's mode again when it returns (`true`). Returns the monitor's area when fullscreen
/// is back in effect, for the window to cover.
pub fn fullscreen_active(active: bool) -> Option<RECT> {
    let (monitor, mode, in_effect) = with_fullscreen(|state| state.clone())?;
    if active == in_effect {
        return None;
    }
    let now = if active {
        set_mode(&monitor.device, mode)
    } else {
        reset_mode(&monitor.device);
        false
    };
    with_fullscreen(|state| {
        if let Some((.., in_effect)) = state {
            *in_effect = now;
        }
    });
    if now { area_now(&monitor) } else { None }
}

/// Whether the window is fullscreen with a display mode of its own (one the desktop did not
/// have).
pub fn is_fullscreen() -> bool {
    with_fullscreen(|state| state.is_some())
}

/// Puts the desktop's display mode back if fullscreen changed it.
pub fn leave_fullscreen() {
    let was = with_fullscreen(Option::take);
    sb4_input::steam::display_mode_taken(false);
    if let Some((monitor, _, true)) = was {
        reset_mode(&monitor.device);
    }
}

/// Where a `width`×`height` window goes to sit in the middle of `area`.
pub fn centred(area: &RECT, width: i32, height: i32) -> (i32, i32) {
    let x = area.left + ((area.right - area.left) - width).max(0) / 2;
    let y = area.top + ((area.bottom - area.top) - height).max(0) / 2;
    (x, y)
}
