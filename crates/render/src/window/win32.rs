//! The Win32 back end of the game window: the window class and its procedures, the message loop,
//! the decoding of keyboard and mouse messages, and everything the game asks Windows about the
//! window and its monitor. What is drawn, and the input's meaning, is in the parent module.

use super::{APP, App, FOCUSED, MESSAGES_EVERY, MODAL, Placed, VR_MESSAGES_EVERY, VrStep, Wake, WindowShape, fail, finish_create, focus, key_event, mouse_button, mouse_leave, mouse_move, shutdown, cursor_hidden, settle_now, waiting, wheel, with_app};
use crate::gpu::NativeWindow;
use crate::{Options, placement, titlebar};
use sb4_gx::FrameSink;
use sb4_settings::{DisplaySettings, WindowMode};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_LSHIFT, VK_RSHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The cursor left the client area (requested with `TrackMouseEvent`).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Files were dropped on a window that takes them ([`accept_drops`]).
const WM_DROPFILES: u32 = 0x0233;

#[link(name = "shell32")]
unsafe extern "system" {
    fn DragAcceptFiles(hwnd: HWND, accept: i32);
    fn DragQueryFileW(drop: *mut std::ffi::c_void, index: u32, name: *mut u16, length: u32) -> u32;
    fn DragFinish(drop: *mut std::ffi::c_void);
}

/// Has the window tell of the files dropped on it.
fn accept_drops(hwnd: HWND) {
    // SAFETY: only sets a flag of the window.
    unsafe { DragAcceptFiles(hwnd, 1) };
}

/// The files a drop holds, which is then let go of.
fn dropped_files(drop: *mut std::ffi::c_void) {
    // SAFETY: `drop` is the handle of WM_DROPFILES, valid until DragFinish; the name buffer is as long as it says.
    unsafe {
        let count = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
        for index in 0..count {
            let mut name = vec![0u16; 1024];
            let length = DragQueryFileW(drop, index, name.as_mut_ptr(), name.len() as u32) as usize;
            let path = String::from_utf16_lossy(&name[..length.min(name.len())]);
            super::dropped::file(path.into());
        }
        DragFinish(drop);
    }
}

/// Posted by the guest thread: frames are waiting.
const WM_FRAMES: u32 = WM_APP + 1;
/// Posted by [`exit`]: shut down with exit code `wparam`.
const WM_EXIT: u32 = WM_APP + 2;
/// Posted by [`focus_changed`] when the app was in use: settle what the game is held for.
const WM_SETTLE: u32 = WM_APP + 3;
/// Posted by the settings menu: put the window where the settings now say (see
/// [`App::place`]).
const WM_PLACE: u32 = WM_APP + 4;

/// What the parent module asks of the window, which is a Win32 window: its handles. Every
/// method is for the window's own thread.
#[derive(Clone, Copy)]
pub(super) struct Platform {
    /// The window the player sees, with the title bar's frame if it has one.
    pub(super) hwnd: HWND,
    /// What the renderer draws on: the window, or with the game's title bar, the window under it.
    pub(super) surface: HWND,
    pub(super) instance: windows_sys::Win32::Foundation::HINSTANCE,
    /// Where a framed window goes in place of the middle of its monitor ([`Options::window_at`]).
    pub(super) at: Option<(i32, i32)>,
}

impl Platform {
    /// The size of what is drawn on, in pixels.
    pub(super) fn client_size(&self) -> (u32, u32) {
        client_size(self.surface)
    }

    /// The player has the window minimised: nothing is drawn.
    pub(super) fn is_minimised(&self) -> bool {
        unsafe { IsIconic(self.hwnd) != 0 }
    }

    pub(super) fn set_title(&self, title: &str) {
        let title = wide(title);
        unsafe { SetWindowTextW(self.hwnd, title.as_ptr()) };
    }

    /// Takes the window off the screen (the program is ending).
    pub(super) fn hide(&self) {
        // SAFETY: the window is this thread's, and the call only changes whether it shows.
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// The name Windows gives the monitor the window is on (empty where it finds none).
    pub(super) fn monitor_device(&self) -> String {
        placement::monitor_of(self.hwnd).as_ref().map(placement::device_name).unwrap_or_default()
    }

    /// The refresh rate of the monitor the window is on now, in Hz, if Windows says.
    pub(super) fn refresh_rate(&self) -> Option<u32> {
        placement::monitor_of(self.hwnd).as_ref().and_then(placement::refresh_rate)
    }

    /// Puts the window where `display` says, as far as a running game can, in the way its `shape`
    /// asks (see [`super::App::place`]): a framed window takes the new size, in the middle of the
    /// chosen monitor; a borderless one covers that monitor; a fullscreen one switches it to the
    /// settings' mode. `None` where the monitor is not found.
    pub(super) fn place(&self, shape: WindowShape, display: &DisplaySettings) -> Option<Placed> {
        let monitor = placement::chosen_monitor(display)?;
        let hwnd = self.hwnd;
        let cover = |r: RECT| unsafe {
            SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        };
        let covers = match shape {
            WindowShape::Covering => {
                cover(monitor.area);
                true
            }
            WindowShape::Fullscreen => match placement::switch_fullscreen(&monitor, display) {
                Some(area) => {
                    cover(area);
                    !placement::is_fullscreen()
                }
                None => {
                    cover(monitor.area);
                    !placement::is_fullscreen()
                }
            },
            WindowShape::Framed => unsafe {
                if IsZoomed(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                // On the monitor first, so it is sized at that monitor's scale.
                if self.at.is_none() && placement::monitor_of(hwnd).map(|m| placement::device_name(&m)) != Some(placement::device_name(&monitor)) {
                    SetWindowPos(hwnd, std::ptr::null_mut(), monitor.work.left, monitor.work.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                // The settings' size is the picture's; the frame (and the title bar) go round it.
                let dpi = GetDpiForWindow(hwnd).max(96);
                let (w, h) = if titlebar::has_bar() {
                    titlebar::window_size(dpi, display.width, display.height)
                } else {
                    let mut r = RECT { left: 0, top: 0, right: display.width as i32, bottom: display.height as i32 };
                    AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, 0, 0, dpi);
                    (r.right - r.left, r.bottom - r.top)
                };
                let (w, h) = (w.min(monitor.work.right - monitor.work.left), h.min(monitor.work.bottom - monitor.work.top));
                let (x, y) = self.at.unwrap_or_else(|| placement::centred(&monitor.work, w, h));
                SetWindowPos(hwnd, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                false
            },
        };
        Some(Placed { monitor: placement::device_name(&monitor), covers })
    }

    /// What the renderer makes its Vulkan surface from.
    pub(super) fn native_window(&self) -> NativeWindow {
        NativeWindow::Win32 { hwnd: self.surface as isize, hinstance: self.instance as isize }
    }

    /// Lets other threads reach this window, through [`wake`] and [`window_thread`]. Called once,
    /// on the window's thread.
    pub(super) fn register(&self) {
        let _ = WINDOW.set((PostTarget(self.hwnd), std::thread::current().id()));
    }
}

/// Asks the window's thread to do what `w` says, from any thread (it is posted as a message,
/// which also wakes the message loop). Does nothing before the window is registered.
pub(super) fn wake(w: Wake) {
    let Some((target, _)) = WINDOW.get() else { return };
    let (message, wparam) = match w {
        Wake::Frames => (WM_FRAMES, 0),
        Wake::Exit(code) => (WM_EXIT, code as u32 as usize),
        Wake::Settle => (WM_SETTLE, 0),
        Wake::Place => (WM_PLACE, 0),
        Wake::Close => (WM_CLOSE, 0),
    };
    unsafe { PostMessageW(target.0, message, wparam, 0) };
}

/// The thread that owns the window, once it is registered.
pub(super) fn window_thread() -> Option<std::thread::ThreadId> {
    WINDOW.get().map(|(_, thread)| *thread)
}

/// Gives the monitor its desktop display mode back if the game switched it.
pub(super) fn leave_fullscreen() {
    placement::leave_fullscreen();
}

/// Ends the process at once, telling none of its libraries (see `shutdown`).
pub(super) fn end_now(code: i32) {
    // SAFETY: the process ends; nothing runs after it.
    unsafe { windows_sys::Win32::System::Threading::TerminateProcess(windows_sys::Win32::System::Threading::GetCurrentProcess(), code as u32) };
}

/// The window handle, for posting from the guest thread. Posting is thread-safe.
struct PostTarget(HWND);
unsafe impl Send for PostTarget {}
unsafe impl Sync for PostTarget {}

/// The window, and the thread that owns it, once it exists.
static WINDOW: OnceLock<(PostTarget, std::thread::ThreadId)> = OnceLock::new();

pub struct Display {
    hwnd: HWND,
    aspect: f64,
    refresh_rate: Option<u32>,
    /// Played in a VR headset.
    vr: bool,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(hwnd, &mut r) };
    ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32)
}

thread_local! {
    /// A leave notification has been requested for the cursor.
    static TRACKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Where on the screen the middle button was pressed.
    static DRAGGED_FROM: std::cell::Cell<(i32, i32)> = const { std::cell::Cell::new((0, 0)) };
}

/// Whether the message being handled, for the left Ctrl key, is one Windows makes up: on a
/// keyboard with an AltGr key, it sends that for each press and release of AltGr, right before
/// AltGr's own (the right Alt) and at the same time. Nobody has touched Ctrl.
fn alt_gr_follows(hwnd: HWND) -> bool {
    let mut next: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: only looks at the next key message, which stays in the queue.
    unsafe {
        // Before looking: that makes the next message's time the one given here.
        let time = GetMessageTime() as u32;
        PeekMessageW(&mut next, hwnd, WM_KEYFIRST, WM_KEYLAST, PM_NOREMOVE) != 0
            && matches!(next.message, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP)
            && (next.lParam >> 16) & 0xFF == 0x38
            && (next.lParam >> 24) & 1 != 0
            && next.time == time
    }
}

/// Keeps the screen on and the PC awake while the game is played (its window has the focus):
/// Windows counts the keyboard and the mouse as someone being there, but not a gamepad.
fn keep_awake(playing: bool) {
    let needs = if playing { ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { 0 };
    // SAFETY: no preconditions; it holds for this thread, the window's, until the next call.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | needs) };
}

/// The text on the clipboard.
pub(super) fn clipboard() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const UNICODE_TEXT: u32 = 13;
    // SAFETY: the data is read only while the clipboard is open and the data locked, and no
    // further than its size.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let data = GetClipboardData(UNICODE_TEXT);
        let letters = if data.is_null() { std::ptr::null() } else { GlobalLock(data) as *const u16 };
        let text = (!letters.is_null()).then(|| {
            let all = std::slice::from_raw_parts(letters, GlobalSize(data) / 2);
            let text = String::from_utf16_lossy(all.split(|&letter| letter == 0).next().unwrap_or_default());
            GlobalUnlock(data);
            text
        });
        CloseClipboard();
        text
    }
}

/// Puts a text on the clipboard.
pub(super) fn set_clipboard(text: &str) {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const UNICODE_TEXT: u32 = 13;
    let letters: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the memory is as long as the letters written to it, and is the system's once the clipboard took it.
    unsafe {
        let data = GlobalAlloc(GMEM_MOVEABLE, letters.len() * 2);
        let to = if data.is_null() { std::ptr::null_mut() } else { GlobalLock(data) as *mut u16 };
        if to.is_null() {
            return;
        }
        to.copy_from_nonoverlapping(letters.as_ptr(), letters.len());
        GlobalUnlock(data);
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            GlobalFree(data);
            return;
        }
        EmptyClipboard();
        if SetClipboardData(UNICODE_TEXT, data).is_null() {
            GlobalFree(data);
        }
        CloseClipboard();
    }
}

/// Keyboard, mouse and focus messages: decoded and passed to the parent module's input functions.
/// `None` for other messages.
fn input_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    use sb4_settings::MouseButton;
    let at = || ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
    let mouse = |button: MouseButton, down: bool| {
        let held = mouse_button(button, down, at(), client_size(hwnd));
        // Keep receiving the release when it happens outside the window.
        unsafe {
            if down {
                SetCapture(hwnd);
            } else if !held {
                ReleaseCapture();
            }
        }
    };
    match msg {
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
            let code = ((lparam >> 16) & 0xFF) as u8;
            let extended = (lparam >> 24) & 1 != 0;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            if code == 0x1D && !extended && alt_gr_follows(hwnd) {
                return Some(0);
            }
            let key = sb4_input::scancode::key(code, extended);
            if let Some(key) = key {
                // (The function keys do nothing with Alt held, or when the key repeats.)
                key_event(key, down, msg == WM_SYSKEYDOWN || (lparam >> 30) & 1 != 0);
            }
            // With both Shift keys held, Windows tells of the second release only: the other one,
            // if it is up by now, is let go with it. (If: with Num Lock on, Windows makes up
            // releases of a Shift that is held.)
            if !down && !extended && matches!(code, 0x2A | 0x36) {
                for (shift, key) in [(VK_LSHIFT, sb4_settings::Key::ShiftLeft), (VK_RSHIFT, sb4_settings::Key::ShiftRight)] {
                    if Some(key) != sb4_input::scancode::key(code, false) && unsafe { GetKeyState(shift as i32) } >= 0 {
                        key_event(key, false, false);
                    }
                }
            }
            // Alt+F4 still closes the window; other Alt combinations must not open the
            // window menu, which would pause input.
            if msg == WM_SYSKEYDOWN && key == Some(sb4_settings::Key::F4) {
                return None;
            }
            Some(0)
        }
        WM_SYSCHAR => Some(0),
        WM_DROPFILES => {
            dropped_files(wparam as *mut std::ffi::c_void);
            Some(0)
        }
        WM_CHAR => {
            char::from_u32(wparam as u32).into_iter().for_each(super::typing::letter);
            Some(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            mouse(MouseButton::Left, msg == WM_LBUTTONDOWN);
            Some(0)
        }
        WM_MOUSEWHEEL => {
            // Notches of 120; turned away from the player is up.
            let delta = ((wparam >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
            wheel(delta);
            Some(0)
        }
        WM_RBUTTONDOWN | WM_RBUTTONUP => {
            mouse(MouseButton::Right, msg == WM_RBUTTONDOWN);
            Some(0)
        }
        WM_MBUTTONDOWN | WM_MBUTTONUP => {
            let turned = sb4_input::camera::dragging();
            mouse(MouseButton::Middle, msg == WM_MBUTTONDOWN);
            if msg == WM_MBUTTONDOWN {
                let mut at = POINT { x: 0, y: 0 };
                unsafe { GetCursorPos(&mut at) };
                DRAGGED_FROM.with(|from| from.set((at.x, at.y)));
            } else if turned {
                // The arrow goes back where the turn of the camera began, as the game's pointer stayed there.
                let (x, y) = DRAGGED_FROM.with(|from| from.get());
                unsafe { SetCursorPos(x, y) };
            }
            Some(0)
        }
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            let button = if (wparam >> 16) & 0xFFFF == 1 { MouseButton::Extra1 } else { MouseButton::Extra2 };
            mouse(button, msg == WM_XBUTTONDOWN);
            Some(1)
        }
        WM_MOUSEMOVE => {
            mouse_move(at(), client_size(hwnd));
            if !TRACKING.with(|t| t.replace(true)) {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe { TrackMouseEvent(&mut track) };
            }
            Some(0)
        }
        WM_MOUSELEAVE => {
            TRACKING.with(|t| t.set(false));
            mouse_leave();
            Some(0)
        }
        // The game draws its own pointer over the picture (but not over the settings menu).
        WM_SETCURSOR if (lparam & 0xFFFF) as u32 == HTCLIENT => {
            if cursor_hidden() {
                unsafe { SetCursor(std::ptr::null_mut()) };
                Some(1)
            } else {
                None
            }
        }
        WM_SETFOCUS => {
            keep_awake(true);
            focus(true);
            Some(0)
        }
        WM_KILLFOCUS => {
            keep_awake(false);
            focus(false);
            Some(0)
        }
        _ => None,
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let Some(result) = input_message(hwnd, msg, wparam, lparam) {
        return result;
    }
    // A framed window's own title bar (with it, the game is drawn in `view_proc`'s window).
    if let Some(result) = titlebar::message(hwnd, msg, wparam, lparam) {
        return result;
    }
    match msg {
        WM_FRAMES => {
            with_app(App::draw_pending);
            0
        }
        // Drawing between game frames waits for messages; a resize's modal loop does not let
        // that loop run, so it shows the game's own frames only until it ends.
        WM_SIZE => {
            let (w, h) = ((lparam & 0xFFFF) as u32, ((lparam >> 16) & 0xFFFF) as u32);
            with_app(|app| app.renderer.resize(w, h));
            0
        }
        WM_ERASEBKGND => 1,
        WM_ENTERSIZEMOVE | WM_ENTERMENULOOP => {
            MODAL.with(|m| m.set(true));
            with_app(App::draw_pending);
            0
        }
        WM_EXITSIZEMOVE | WM_EXITMENULOOP => {
            MODAL.with(|m| m.set(false));
            0
        }
        // Fullscreen gives the desktop its display mode back while the game is in the
        // background, and takes its own again on return.
        WM_ACTIVATEAPP if placement::is_fullscreen() => {
            let active = wparam != 0;
            unsafe {
                if active {
                    if let Some(r) = placement::fullscreen_active(true) {
                        ShowWindow(hwnd, SW_RESTORE);
                        SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_SHOWWINDOW);
                    }
                } else {
                    ShowWindow(hwnd, SW_MINIMIZE);
                    placement::fullscreen_active(false);
                }
            }
            0
        }
        // The desktop has another shape, or a monitor came or went: a window that covers one
        // covers it as it is now (or the primary one, if it has gone).
        WM_DISPLAYCHANGE => {
            let covers = with_app(|app| app.covers.clone()).flatten();
            if let Some(monitor) = covers.as_ref().and_then(placement::chosen_monitor) {
                let r = monitor.area;
                unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            }
            0
        }
        // Windows is shutting down or the player signing out, and ends the program after this: a
        // save being written is finished first.
        WM_ENDSESSION if wparam != 0 => {
            // (Steam ends with the session.)
            sb4_input::steam::leave_alone();
            shutdown(0)
        }
        WM_SETTLE => {
            settle_now();
            0
        }
        WM_PLACE => {
            // Busy further up the stack (a message sent while the renderer works): again later.
            if with_app(App::place).is_none() && APP.with(|app| app.try_borrow_mut().is_err()) {
                unsafe { PostMessageW(hwnd, WM_PLACE, 0, 0) };
            }
            0
        }
        WM_EXIT => shutdown(wparam as u32 as i32),
        WM_CLOSE | WM_DESTROY => shutdown(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The window the game is drawn in under a framed window's title bar (see [`titlebar`]). The
/// mouse is read here; the keyboard and focus stay with the main window.
unsafe extern "system" fn view_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let Some(result) = input_message(hwnd, msg, wparam, lparam) {
        return result;
    }
    match msg {
        WM_SIZE => {
            let (w, h) = ((lparam & 0xFFFF) as u32, ((lparam >> 16) & 0xFFFF) as u32);
            with_app(|app| app.renderer.resize(w, h));
            0
        }
        WM_ERASEBKGND => 1,
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub fn create(options: Options) -> Result<(Display, FrameSink), String> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("SB4RecompWindow");
        // The program's own icon (resource 1, put in by the game's build script) for the taskbar
        // and Alt+Tab; none when the program was built without one.
        let icon = |side: i32| LoadImageW(instance, std::ptr::without_provenance(1), IMAGE_ICON, side, side, LR_SHARED);
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: icon(GetSystemMetrics(SM_CXICON)),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: icon(GetSystemMetrics(SM_CXSMICON)),
        };
        if RegisterClassExW(&class) == 0 {
            return Err("register the window class".into());
        }
        let title = wide(&options.title);
        // The monitor, then the window: framed at the settings' size in the middle of the
        // monitor's work area, or covering the whole monitor (borderless), or covering it with
        // its display mode switched to the settings' resolution (fullscreen).
        let display = &options.display;
        let monitor = placement::chosen_monitor(display);
        let mut mode = display.window_mode;
        let mut area = monitor.as_ref().map(|m| m.area);
        if mode == WindowMode::Fullscreen {
            match monitor.as_ref().and_then(|m| placement::enter_fullscreen(m, display)) {
                Some(changed) => area = Some(changed),
                None => mode = WindowMode::Borderless,
            }
        }
        let framed = mode == WindowMode::Windowed || area.is_none();
        // A framed window gets the game's own title bar, drawn from its files; where they
        // cannot be read, Windows' own.
        let bar = match framed {
            true => titlebar::Art::load(&options.game_files).map_err(|e| eprintln!("[title bar] {e}; keeping Windows' own")).ok(),
            false => None,
        };
        let style = match (framed, bar.is_some()) {
            (true, true) => WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            (true, false) => WS_OVERLAPPEDWINDOW,
            (false, _) => WS_POPUP,
        };
        // A framed window opens on its monitor first, so it is sized at that monitor's scale.
        let start = match (framed, area, monitor.as_ref()) {
            (false, Some(a), _) => (a.left, a.top, a.right - a.left, a.bottom - a.top),
            (true, _, Some(m)) => options.window_at.map_or((m.work.left, m.work.top, 640, 480), |(x, y)| (x, y, 640, 480)),
            _ => (CW_USEDEFAULT, CW_USEDEFAULT, 1280, 720),
        };
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            start.0,
            start.1,
            start.2,
            start.3,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            placement::leave_fullscreen();
            return Err("create the window".into());
        }
        accept_drops(hwnd);
        // What the renderer draws on: the window, or with the title bar, the window under it.
        let mut surface = hwnd;
        if framed {
            accent(hwnd);
            // The HD pack's copies of the bar's pictures follow when a thread has read them.
            let sharper = options.settings.hd_pack.clone().map(|pack| (options.game_files.clone(), pack));
            if let Some(art) = bar
                && let Some(view) = titlebar::install(hwnd, instance, art, Some(view_proc), sharper)
            {
                surface = view;
                accept_drops(view);
            }
            // The settings' size is the picture's, in pixels; the frame (and the title bar) go
            // round it.
            let dpi = GetDpiForWindow(hwnd).max(96);
            let (mut w, mut h) = if surface != hwnd {
                titlebar::window_size(dpi, display.width, display.height)
            } else {
                let mut r = RECT { left: 0, top: 0, right: display.width as i32, bottom: display.height as i32 };
                AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, 0, 0, dpi);
                (r.right - r.left, r.bottom - r.top)
            };
            match monitor.as_ref() {
                Some(m) => {
                    w = w.min(m.work.right - m.work.left);
                    h = h.min(m.work.bottom - m.work.top);
                    let (x, y) = options.window_at.unwrap_or_else(|| placement::centred(&m.work, w, h));
                    SetWindowPos(hwnd, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER);
                }
                None => {
                    SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER);
                }
            }
        }
        if options.background {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
            // Started from a shortcut that says "minimised", it opens so: but the picture takes its
            // shape from the window.
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
        }
        // Windows tells a window when it gets the focus and loses it, not that it opened without:
        // the player may be working in another program by now.
        let focused = GetForegroundWindow() == hwnd;
        sb4_input::focus(focused);
        keep_awake(focused);
        // (What holds the game still in the background, as the player chose, goes by it too.)
        FOCUSED.with(|f| f.set(focused));
        let refresh_rate = monitor.as_ref().and_then(placement::refresh_rate);
        let device = monitor.as_ref().map(|m| placement::device_name(m)).unwrap_or_default();
        let platform = Platform { hwnd, surface, instance, at: options.window_at };
        let made = finish_create(&options, platform, framed, placement::is_fullscreen(), refresh_rate, &device)?;
        Ok((Display { hwnd, aspect: made.aspect, refresh_rate, vr: made.vr }, made.sink))
    }
}

impl Display {
    /// The picture's aspect ratio, width over height.
    pub fn aspect(&self) -> f64 {
        self.aspect
    }

    /// The refresh rate of the monitor the window opened on, in Hz, if the system says.
    pub fn refresh_rate(&self) -> Option<u32> {
        self.refresh_rate
    }

    /// Runs the window until it is closed, then exits the process: handles messages, and
    /// between them draws frames between game frames while there are any to draw.
    pub fn run(self) -> ! {
        let _ = self.hwnd;
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        if self.vr {
            self.run_vr(msg);
        }
        // Waits for a game frame's turn: the system timer, kept at 1 ms, woke the loop up to 2
        // or 3 ms late (frames drawn as they come were then shown that much late); a timer of
        // high resolution wakes it within a fraction of one. (Null where Windows has none,
        // before Windows 10 1803: the system timer then.)
        let timer = unsafe {
            windows_sys::Win32::System::Threading::CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                windows_sys::Win32::System::Threading::CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                windows_sys::Win32::System::Threading::TIMER_ALL_ACCESS,
            )
        };
        loop {
            let pumping = sb4_perf::timing();
            let began = Instant::now();
            // Input first: the game's frames come as posted messages, which Windows hands out
            // before input; and the tick has its turn at least every `MESSAGES_EVERY`.
            let mut cut = false;
            while unsafe { next_message(&mut msg) } {
                if msg.message == WM_QUIT {
                    shutdown(0);
                }
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if began.elapsed() >= MESSAGES_EVERY {
                    cut = true;
                    break;
                }
            }
            // With the frames drawn from messages (`WM_FRAMES`) in it: long means a frame with
            // much to load, or the window system holding the thread up.
            sb4_perf::slow_over("window messages handled", pumping, Duration::from_millis(50));
            let ticking = sb4_perf::timing();
            let wait = with_app(App::tick).flatten();
            sb4_perf::slow_over("window tick", ticking, Duration::from_millis(50));
            // Messages left waiting: not waited for (they are not new to `WaitMessage`).
            if cut {
                continue;
            }
            match wait {
                // Frames waiting with no message to draw them by (see `App::draw_pending`):
                // never waited for.
                None if waiting() > 0 => unsafe {
                    PostMessageW(self.hwnd, WM_FRAMES, 0, 0);
                },
                // Nothing to draw until the game's next frame, which comes as a message.
                None => unsafe {
                    WaitMessage();
                },
                // (In units of 100 ns, negative: from now.)
                Some(wait)
                    if wait >= Duration::from_millis(1)
                        && !timer.is_null()
                        && unsafe {
                            windows_sys::Win32::System::Threading::SetWaitableTimer(timer, &-((wait.as_nanos() / 100) as i64), 0, None, std::ptr::null(), 0)
                        } != 0 =>
                unsafe {
                    MsgWaitForMultipleObjects(1, &timer, 0, u32::MAX, QS_ALLINPUT);
                },
                Some(wait) if wait >= Duration::from_millis(1) => unsafe {
                    // The host keeps the system timer at 1 ms, so this wakes close to on time;
                    // the rest is waited out by the loop itself.
                    MsgWaitForMultipleObjects(0, std::ptr::null(), 0, wait.as_millis() as u32, QS_ALLINPUT);
                },
                Some(wait) if !wait.is_zero() => std::thread::yield_now(),
                Some(_) => {}
            }
        }
    }
}

/// Takes the window thread's next message, input before the rest; false where there is none.
unsafe fn next_message(msg: &mut MSG) -> bool {
    unsafe {
        PeekMessageW(msg, std::ptr::null_mut(), 0, 0, PM_REMOVE | PM_QS_INPUT) != 0 || PeekMessageW(msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0
    }
}

impl Display {
    /// VR: handles messages, and draws a frame each time the headset wants one (waiting on
    /// the runtime sets the pace); while it shows nothing, waits for messages a little.
    fn run_vr(&self, mut msg: MSG) -> ! {
        loop {
            let began = Instant::now();
            while unsafe { next_message(&mut msg) } {
                if msg.message == WM_QUIT {
                    shutdown(0);
                }
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if began.elapsed() >= VR_MESSAGES_EVERY {
                    break;
                }
            }
            // Quitting and failing release the app, so they come after it is let go.
            match with_app(App::vr_frame) {
                Some(VrStep::Drew) => {}
                Some(VrStep::Exit) => shutdown(0),
                Some(VrStep::Failed(e)) => fail(e),
                Some(VrStep::Idle) | None => unsafe {
                    MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 10, QS_ALLINPUT);
                },
            }
        }
    }
}

/// The launcher's look: rounded corners and a one-pixel edge in the blue of the title bar's sky.
/// Windows before 11 ignores both and keeps its own frame.
fn accent(hwnd: HWND) {
    let corner = DWMWCP_ROUND;
    // COLORREF: 0x00BBGGRR.
    let [r, g, b, _] = sb4_look::ui::color::WINDOW_EDGE.to_array();
    let border = u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16;
    // SAFETY: `hwnd` is this window's live handle; each attribute is passed with its own size.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as _,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as _,
            &border as *const _ as *const _,
            std::mem::size_of_val(&border) as u32,
        );
    }
}
