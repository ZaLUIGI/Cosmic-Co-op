//! The game's window on Linux: SDL 3's, on Wayland or X11, whichever the desktop runs and SDL
//! takes (`SDL_VIDEO_DRIVER` chooses). The surface Vulkan draws on is made from the window's
//! own Wayland surface or X11 window; SDL draws nothing.
//!
//! Other threads wake the window's thread with an event of the game's own (pushing an event is
//! the one thing SDL lets any thread do): the guest thread when it queues a frame, `exit` and
//! the settings menu's changes. Everything else is SDL's events, taken on this thread only.
//!
//! A framed window has the desktop's own frame and title bar (Windows has the game's own
//! title bar). Borderless covers the chosen monitor as SDL's desktop fullscreen; fullscreen
//! switches the monitor to the settings' mode, where the desktop allows it (Wayland's
//! compositors scale a mode they do not switch to).

use super::{APP, App, FOCUSED, MESSAGES_EVERY, Placed, VR_MESSAGES_EVERY, VrStep, Wake, WindowShape, cursor_hidden, fail, finish_create, focus, key_event, mouse_button};
use super::{mouse_leave, mouse_move, settle_now, shutdown, waiting, wheel, with_app};
#[cfg(target_os = "android")]
use super::{MENU_SHOWN, Screen, mouse_held, on_a_phone, toggle_menu, touch};
use crate::Options;
use crate::gpu::NativeWindow;
use sb4_gx::FrameSink;
use sb4_sdl::event::{self, Event};
use sb4_sdl::{DisplayMode, Rect};
use sb4_settings::{DisplaySettings, WindowMode};
use std::cell::Cell;
use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::{Duration, Instant};

/// SDL's `SDL_Window`, only ever held by pointer.
type SdlWindow = *mut c_void;

/// `SDL_WindowFlags` used.
const FULLSCREEN: u64 = 0x1;
const HIDDEN: u64 = 0x8;
const RESIZABLE: u64 = 0x20;
const MINIMIZED: u64 = 0x40;
const MAXIMIZED: u64 = 0x80;
const INPUT_FOCUS: u64 = 0x200;
const HIGH_PIXEL_DENSITY: u64 = 0x2000;
const VULKAN: u64 = 0x1000_0000;

/// `SDL_WINDOWPOS_CENTERED_DISPLAY(display)`.
fn centred_on(display: u32) -> c_int {
    (0x2FFF_0000 | display) as c_int
}

/// `SDL_SCANCODE_AC_BACK`: Android's Back.
#[cfg(target_os = "android")]
const ANDROID_BACK: u32 = 282;

/// The functions of SDL the window calls, as its headers declare them.
struct Api {
    create_window: unsafe extern "C" fn(*const c_char, c_int, c_int, u64) -> SdlWindow,
    set_window_title: unsafe extern "C" fn(SdlWindow, *const c_char) -> bool,
    set_window_position: unsafe extern "C" fn(SdlWindow, c_int, c_int) -> bool,
    set_window_size: unsafe extern "C" fn(SdlWindow, c_int, c_int) -> bool,
    set_window_resizable: unsafe extern "C" fn(SdlWindow, bool) -> bool,
    set_window_fullscreen_mode: unsafe extern "C" fn(SdlWindow, *const DisplayMode) -> bool,
    set_window_fullscreen: unsafe extern "C" fn(SdlWindow, bool) -> bool,
    get_window_flags: unsafe extern "C" fn(SdlWindow) -> u64,
    get_window_size_in_pixels: unsafe extern "C" fn(SdlWindow, *mut c_int, *mut c_int) -> bool,
    get_window_pixel_density: unsafe extern "C" fn(SdlWindow) -> f32,
    #[cfg(target_os = "android")]
    get_window_display_scale: unsafe extern "C" fn(SdlWindow) -> f32,
    #[cfg(target_os = "android")]
    get_window_safe_area: unsafe extern "C" fn(SdlWindow, *mut Rect) -> bool,
    get_window_properties: unsafe extern "C" fn(SdlWindow) -> u32,
    get_pointer_property: unsafe extern "C" fn(u32, *const c_char, *mut c_void) -> *mut c_void,
    get_number_property: unsafe extern "C" fn(u32, *const c_char, i64) -> i64,
    show_window: unsafe extern "C" fn(SdlWindow) -> bool,
    hide_window: unsafe extern "C" fn(SdlWindow) -> bool,
    restore_window: unsafe extern "C" fn(SdlWindow) -> bool,
    sync_window: unsafe extern "C" fn(SdlWindow) -> bool,
    set_window_icon: unsafe extern "C" fn(SdlWindow, *mut c_void) -> bool,
    create_surface_from: unsafe extern "C" fn(c_int, c_int, u32, *mut c_void, c_int) -> *mut c_void,
    destroy_surface: unsafe extern "C" fn(*mut c_void),
    get_display_for_window: unsafe extern "C" fn(SdlWindow) -> u32,
    get_display_name: unsafe extern "C" fn(u32) -> *const c_char,
    get_display_usable_bounds: unsafe extern "C" fn(u32, *mut Rect) -> bool,
    get_current_display_mode: unsafe extern "C" fn(u32) -> *const DisplayMode,
    get_closest_fullscreen_display_mode: unsafe extern "C" fn(u32, c_int, c_int, f32, bool, *mut DisplayMode) -> bool,
    poll_event: unsafe extern "C" fn(*mut Event) -> bool,
    wait_event_timeout: unsafe extern "C" fn(*mut Event, i32) -> bool,
    push_event: unsafe extern "C" fn(*mut Event) -> bool,
    register_events: unsafe extern "C" fn(c_int) -> u32,
    disable_screen_saver: unsafe extern "C" fn() -> bool,
    enable_screen_saver: unsafe extern "C" fn() -> bool,
    show_cursor: unsafe extern "C" fn() -> bool,
    hide_cursor: unsafe extern "C" fn() -> bool,
    start_text_input: unsafe extern "C" fn(SdlWindow) -> bool,
    stop_text_input: unsafe extern "C" fn(SdlWindow) -> bool,
    set_text_input_area: unsafe extern "C" fn(SdlWindow, *const Rect, c_int) -> bool,
    get_clipboard_text: unsafe extern "C" fn() -> *mut c_char,
    set_clipboard_text: unsafe extern "C" fn(*const c_char) -> bool,
    free: unsafe extern "C" fn(*mut c_void),
}

impl Api {
    fn load() -> Result<Api, String> {
        // Each is a plain function pointer of the type its field declares.
        macro_rules! function {
            ($name:literal) => {
                unsafe { sb4_sdl::function(concat!($name, "\0").as_bytes())? }
            };
        }
        Ok(Api {
            create_window: function!("SDL_CreateWindow"),
            set_window_title: function!("SDL_SetWindowTitle"),
            set_window_position: function!("SDL_SetWindowPosition"),
            set_window_size: function!("SDL_SetWindowSize"),
            set_window_resizable: function!("SDL_SetWindowResizable"),
            set_window_fullscreen_mode: function!("SDL_SetWindowFullscreenMode"),
            set_window_fullscreen: function!("SDL_SetWindowFullscreen"),
            get_window_flags: function!("SDL_GetWindowFlags"),
            get_window_size_in_pixels: function!("SDL_GetWindowSizeInPixels"),
            get_window_pixel_density: function!("SDL_GetWindowPixelDensity"),
            #[cfg(target_os = "android")]
            get_window_display_scale: function!("SDL_GetWindowDisplayScale"),
            #[cfg(target_os = "android")]
            get_window_safe_area: function!("SDL_GetWindowSafeArea"),
            get_window_properties: function!("SDL_GetWindowProperties"),
            get_pointer_property: function!("SDL_GetPointerProperty"),
            get_number_property: function!("SDL_GetNumberProperty"),
            show_window: function!("SDL_ShowWindow"),
            hide_window: function!("SDL_HideWindow"),
            restore_window: function!("SDL_RestoreWindow"),
            sync_window: function!("SDL_SyncWindow"),
            set_window_icon: function!("SDL_SetWindowIcon"),
            create_surface_from: function!("SDL_CreateSurfaceFrom"),
            destroy_surface: function!("SDL_DestroySurface"),
            get_display_for_window: function!("SDL_GetDisplayForWindow"),
            get_display_name: function!("SDL_GetDisplayName"),
            get_display_usable_bounds: function!("SDL_GetDisplayUsableBounds"),
            get_current_display_mode: function!("SDL_GetCurrentDisplayMode"),
            get_closest_fullscreen_display_mode: function!("SDL_GetClosestFullscreenDisplayMode"),
            poll_event: function!("SDL_PollEvent"),
            wait_event_timeout: function!("SDL_WaitEventTimeout"),
            push_event: function!("SDL_PushEvent"),
            register_events: function!("SDL_RegisterEvents"),
            disable_screen_saver: function!("SDL_DisableScreenSaver"),
            enable_screen_saver: function!("SDL_EnableScreenSaver"),
            show_cursor: function!("SDL_ShowCursor"),
            hide_cursor: function!("SDL_HideCursor"),
            start_text_input: function!("SDL_StartTextInput"),
            stop_text_input: function!("SDL_StopTextInput"),
            set_text_input_area: function!("SDL_SetTextInputArea"),
            get_clipboard_text: function!("SDL_GetClipboardText"),
            set_clipboard_text: function!("SDL_SetClipboardText"),
            free: function!("SDL_free"),
        })
    }
}

/// SDL's functions, once the window has loaded them.
static API: OnceLock<Api> = OnceLock::new();

fn api() -> &'static Api {
    API.get().expect("SDL is loaded before the window opens")
}

/// The window, for [`leave_fullscreen`], which may be called before the app exists.
static OPEN: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

thread_local! {
    /// The window shows nothing (minimised, hidden, or covered whole where the desktop says
    /// so): nothing is drawn, as on Windows while it is minimised.
    static UNSEEN: Cell<bool> = const { Cell::new(false) };
    /// The size the renderer was last told, in pixels (none while the window is minimised).
    static TOLD: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    /// The system's cursor is hidden over the window (see [`cursor_hidden`]).
    static CURSOR_HIDDEN: Cell<bool> = const { Cell::new(false) };
    /// SDL was asked for the letters typed (see [`sync_typing`]).
    static TYPING: Cell<bool> = const { Cell::new(false) };
}

/// What the parent module asks of the window: SDL's window and what Vulkan draws on. Every method
/// is for the window's own thread.
pub(super) struct Platform {
    window: SdlWindow,
    /// The window's Wayland surface or X11 window (see [`surface_of`]).
    surface: NativeWindow,
    /// The type of the game's own event (see [`wake`]).
    user: u32,
    /// Borderless or fullscreen: the size of what the window covers (the monitor's, or the
    /// fullscreen mode's).
    covers: Option<(u32, u32)>,
}

impl Platform {
    /// The size of what is drawn on, in pixels.
    pub(super) fn client_size(&self) -> (u32, u32) {
        pixels(self.window)
    }

    /// The size the picture's shape is taken from: what a borderless or fullscreen window covers,
    /// as the window's own size may not be that yet when the game starts (a tiling desktop such as
    /// Hyprland or Sway first places a new window beside the others, and makes it fullscreen a
    /// moment later); a framed window's own.
    pub(super) fn shape_size(&self) -> (u32, u32) {
        self.covers.unwrap_or_else(|| self.client_size())
    }

    /// The window shows nothing: nothing is drawn in between.
    pub(super) fn is_minimised(&self) -> bool {
        UNSEEN.with(|u| u.get()) || unsafe { (api().get_window_flags)(self.window) } & MINIMIZED != 0
    }

    pub(super) fn set_title(&self, title: &str) {
        if let Ok(title) = CString::new(title) {
            unsafe { (api().set_window_title)(self.window, title.as_ptr()) };
        }
    }

    /// Takes the window off the screen (the program is ending).
    pub(super) fn hide(&self) {
        unsafe { (api().hide_window)(self.window) };
    }

    /// The name of the monitor the window is on.
    pub(super) fn monitor_device(&self) -> String {
        let display = unsafe { (api().get_display_for_window)(self.window) };
        sb4_sdl::text_of(unsafe { (api().get_display_name)(display) })
    }

    /// The refresh rate of the monitor the window is on now.
    pub(super) fn refresh_rate(&self) -> Option<u32> {
        refresh_rate(unsafe { (api().get_display_for_window)(self.window) })
    }

    /// Puts the window where `display` says, as far as a running game can, in the way its `shape`
    /// asks (see [`super::App::place`]). `None` where no monitor is found.
    pub(super) fn place(&self, shape: WindowShape, display: &DisplaySettings) -> Option<Placed> {
        let id = chosen_display(display)?;
        let window = self.window;
        let covers = match shape {
            WindowShape::Covering => {
                cover(window, id, None);
                true
            }
            WindowShape::Fullscreen => {
                let mode = closest_mode(id, display);
                cover(window, id, mode.as_ref());
                mode.is_none()
            }
            WindowShape::Framed => {
                let flags = unsafe { (api().get_window_flags)(window) };
                if flags & FULLSCREEN != 0 {
                    unsafe { (api().set_window_fullscreen)(window, false) };
                }
                if flags & MAXIMIZED != 0 {
                    unsafe { (api().restore_window)(window) };
                }
                unsafe { (api().set_window_resizable)(window, true) };
                size_framed(window, Some(id), display);
                false
            }
        };
        Some(Placed { monitor: sb4_sdl::text_of(unsafe { (api().get_display_name)(id) }), covers })
    }

    /// What the renderer makes its Vulkan surface from.
    pub(super) fn native_window(&self) -> NativeWindow {
        self.surface
    }

    /// Lets other threads reach this window, through [`wake`] and [`window_thread`]. Called once,
    /// on the window's thread.
    pub(super) fn register(&self) {
        let _ = WINDOW.set((self.user, std::thread::current()));
    }
}

fn pixels(window: SdlWindow) -> (u32, u32) {
    let (mut w, mut h) = (0, 0);
    unsafe { (api().get_window_size_in_pixels)(window, &mut w, &mut h) };
    (w.max(0) as u32, h.max(0) as u32)
}

/// The refresh rate `display` shows at now.
fn refresh_rate(display: u32) -> Option<u32> {
    let mode = unsafe { (api().get_current_display_mode)(display) };
    (!mode.is_null()).then(|| unsafe { *mode }).and_then(|m| m.hertz()).filter(|&hz| hz > 1)
}

/// The type of the game's own event, which wakes the window's thread from others, and the thread
/// that owns the window, once it is registered.
static WINDOW: OnceLock<(u32, std::thread::Thread)> = OnceLock::new();

/// The event's `code` for each kind of wake.
const FRAMES: i32 = 0;
const EXIT: i32 = 1;
const SETTLE: i32 = 2;
const PLACE: i32 = 3;
const CLOSE: i32 = 4;

/// Asks the window's thread to do what `what` says, as an event of the game's own (from any
/// thread, the window's own too: it is then handled at its loop's next turn). Does nothing before
/// the window is registered.
pub(super) fn wake(what: Wake) {
    let Some((user, thread)) = WINDOW.get() else { return };
    let (code, value) = match what {
        Wake::Frames => (FRAMES, 0),
        Wake::Exit(code) => (EXIT, code),
        Wake::Settle => (SETTLE, 0),
        Wake::Place => (PLACE, 0),
        Wake::Close => (CLOSE, 0),
    };
    // SDL_UserEvent: type, then (after the time) the window @16, code @20, data1 @24.
    let mut event = Event::new();
    event.0[0..4].copy_from_slice(&user.to_ne_bytes());
    event.0[20..24].copy_from_slice(&code.to_ne_bytes());
    event.0[24..32].copy_from_slice(&i64::from(value).to_ne_bytes());
    let Some(api) = API.get() else { return };
    unsafe { (api.push_event)(&mut event) };
    // (Android's window waits for its events in steps: see `wait_for_event`.)
    if cfg!(target_os = "android") {
        thread.unpark();
    }
}

/// Waits up to `wait`, in SDL's whole milliseconds, for an event, and takes it into `event`.
fn wait_for_event(api: &Api, event: &mut Event, wait: Duration) -> bool {
    let wait = wait.min(Duration::from_secs(1));
    if cfg!(target_os = "android") {
        event::wait_in_steps(wait, Duration::from_millis(2), || unsafe { (api.poll_event)(event) })
    } else {
        unsafe { (api.wait_event_timeout)(event, wait.as_millis() as i32) }
    }
}

/// The thread that owns the window, once it is registered.
pub(super) fn window_thread() -> Option<std::thread::ThreadId> {
    WINDOW.get().map(|(_, thread)| thread.id())
}

/// Puts the desktop's display mode back if fullscreen changed it (SDL does when the window
/// leaves fullscreen; a program that just ends would leave the monitor in the game's mode).
pub(super) fn leave_fullscreen() {
    let window = OPEN.load(Ordering::Relaxed);
    let Some(api) = API.get() else { return };
    if !window.is_null() && unsafe { (api.get_window_flags)(window) } & FULLSCREEN != 0 {
        unsafe {
            (api.set_window_fullscreen)(window, false);
            (api.sync_window)(window);
        }
    }
}

/// Ends the process at once, telling none of its libraries (see `shutdown`): nothing registered
/// to run at the end runs, the graphics driver's among them.
pub(super) fn end_now(code: i32) {
    // SAFETY: the process ends; nothing runs after it.
    unsafe { libc::_exit(code) }
}

/// Keeps the screen on while the game is played (its window has the focus): the desktop
/// counts the keyboard and the mouse as someone being there, but not a gamepad.
fn keep_awake(playing: bool) {
    let Some(api) = API.get() else { return };
    unsafe {
        if playing {
            (api.disable_screen_saver)();
        } else {
            (api.enable_screen_saver)();
        }
    }
}

/// SDL's id for the monitor the settings mean (see [`DisplaySettings::choose_monitor`]), else
/// the primary one's.
fn chosen_display(display: &DisplaySettings) -> Option<u32> {
    let monitors = sb4_look::monitors::enumerate();
    let known: Vec<(&str, &str)> = monitors.iter().map(|m| (m.id.as_str(), m.device.as_str())).collect();
    let chosen = monitors.get(display.choose_monitor(&known)).and_then(|m| sb4_look::monitors::sdl_display(&m.device));
    chosen.or_else(|| monitors.first().and_then(|m| sb4_look::monitors::sdl_display(&m.device)))
}

/// The display mode nearest the settings' resolution and refresh rate on `display`, in pixels.
fn closest_mode(display: u32, settings: &DisplaySettings) -> Option<DisplayMode> {
    let mut mode: DisplayMode = unsafe { std::mem::zeroed() };
    let refresh = settings.refresh_rate as f32;
    // (Asked in pixels: modes of a higher density are taken too.)
    let found = unsafe { (api().get_closest_fullscreen_display_mode)(display, settings.width as c_int, settings.height as c_int, refresh, true, &mut mode) };
    found.then_some(mode)
}

/// The part of `display` windows are put in, in the desktop's units.
fn usable(display: u32) -> Option<Rect> {
    let mut r = Rect::default();
    unsafe { (api().get_display_usable_bounds)(display, &mut r) }.then_some(r).filter(|r| r.w > 0 && r.h > 0)
}

/// Gives a framed window the settings' size in pixels (the desktop's frame goes round it), as
/// far as the monitor's usable part takes, in the middle of `display`.
fn size_framed(window: SdlWindow, display: Option<u32>, settings: &DisplaySettings) {
    let api = api();
    let density = unsafe { (api.get_window_pixel_density)(window) };
    let density = if density > 0.0 { density } else { 1.0 };
    let (mut w, mut h) = ((settings.width as f32 / density).round() as c_int, (settings.height as f32 / density).round() as c_int);
    if let Some(area) = display.and_then(usable) {
        (w, h) = (w.min(area.w), h.min(area.h));
    }
    unsafe {
        (api.set_window_size)(window, w.max(1), h.max(1));
        if let Some(display) = display {
            (api.set_window_position)(window, centred_on(display), centred_on(display));
        }
        (api.sync_window)(window);
    }
}

/// Covers `display` with the window: in `mode`, or (none) as the desktop has it.
fn cover(window: SdlWindow, display: u32, mode: Option<&DisplayMode>) {
    let api = api();
    unsafe {
        // A window covering another monitor leaves it first, to be put on this one.
        if (api.get_window_flags)(window) & FULLSCREEN != 0 && (api.get_display_for_window)(window) != display {
            (api.set_window_fullscreen)(window, false);
            (api.sync_window)(window);
        }
        (api.set_window_position)(window, centred_on(display), centred_on(display));
        (api.set_window_fullscreen_mode)(window, mode.map_or(std::ptr::null(), |m| m as *const DisplayMode));
        (api.set_window_fullscreen)(window, true);
        (api.sync_window)(window);
    }
}

/// The program's own icon, from beside the program (`sb4 build` makes it from the game's
/// files), for X11's task bars; Wayland's take the icon the desktop file names.
fn set_icon(window: SdlWindow) {
    let Some(path) = std::env::current_exe().ok().map(|exe| exe.with_extension("png")).filter(|p| p.is_file()) else { return };
    let Ok(file) = std::fs::File::open(&path) else { return };
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let Ok(mut reader) = decoder.read_info() else { return };
    let mut pixels = vec![0u8; reader.output_buffer_size()];
    let Ok(info) = reader.next_frame(&mut pixels) else { return };
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return;
    }
    // SDL_PIXELFORMAT_ABGR8888: the bytes R, G, B, A in turn, on a little-endian machine.
    const RGBA32: u32 = 0x1676_2004;
    let api = api();
    unsafe {
        let surface = (api.create_surface_from)(info.width as c_int, info.height as c_int, RGBA32, pixels.as_mut_ptr().cast(), info.line_size as c_int);
        if !surface.is_null() {
            (api.set_window_icon)(window, surface);
            (api.destroy_surface)(surface);
        }
    }
}

/// What Vulkan draws on: the window's Wayland surface, or its X11 window.
fn surface_of(window: SdlWindow) -> Result<NativeWindow, String> {
    let api = api();
    let props = unsafe { (api.get_window_properties)(window) };
    let pointer = |name: &std::ffi::CStr| unsafe { (api.get_pointer_property)(props, name.as_ptr(), std::ptr::null_mut()) };
    #[cfg(target_os = "android")]
    {
        let window = pointer(c"SDL.window.android.window");
        if !window.is_null() {
            return Ok(NativeWindow::Android { window: window as usize });
        }
    }
    let (display, surface) = (pointer(c"SDL.window.wayland.display"), pointer(c"SDL.window.wayland.surface"));
    if !display.is_null() && !surface.is_null() {
        return Ok(NativeWindow::Wayland { display: display as usize, surface: surface as usize });
    }
    let display = pointer(c"SDL.window.x11.display");
    let window = unsafe { (api.get_number_property)(props, c"SDL.window.x11.window".as_ptr(), 0) };
    if !display.is_null() && window != 0 {
        return Ok(NativeWindow::Xlib { display: display as usize, window: window as u64 });
    }
    Err(if cfg!(target_os = "android") { "the app's window has nothing to draw on yet" } else { "SDL's window is neither a Wayland nor an X11 one: Vulkan cannot draw on it" }.into())
}

/// Opens the window (framed, borderless or fullscreen, on the monitor the settings choose), starts
/// Vulkan on it, and returns it with the sink the game's frames go into. Call on the thread that
/// will run [`Display::run`].
pub fn create(options: Options) -> Result<(Display, FrameSink), String> {
    let version = sb4_sdl::version()?;
    let api = match API.get() {
        Some(api) => api,
        None => {
            let loaded = Api::load()?;
            API.get_or_init(|| loaded)
        }
    };
    // Before SDL's video starts: the desktop knows the game by its desktop file's name; the
    // screen saver is the game's to hold off (see `keep_awake`), only while it is played; a
    // click that brings the window forward is a click too, as on Windows; and a window opened
    // behind the others stays there.
    if let Ok(id) = CString::new(sb4_settings::product::GAME_APP_ID) {
        sb4_sdl::hint(c"SDL_APP_ID", &id);
    }
    if let Ok(name) = CString::new(options.title.as_str()) {
        sb4_sdl::hint(c"SDL_APP_NAME", &name);
    }
    sb4_sdl::hint(c"SDL_VIDEO_ALLOW_SCREENSAVER", c"1");
    sb4_sdl::hint(c"SDL_MOUSE_FOCUS_CLICKTHROUGH", c"1");
    // Android: Back (a key, or a swipe from the screen's edge) comes as a key, and opens the
    // settings menu (see `handle`); by itself it would end the game on the spot.
    #[cfg(target_os = "android")]
    sb4_sdl::hint(c"SDL_ANDROID_TRAP_BACK_BUTTON", c"1");
    // SDL lets a window that can be resized turn upright, whatever the app's manifest says.
    #[cfg(target_os = "android")]
    sb4_sdl::hint(c"SDL_ORIENTATIONS", c"LandscapeLeft LandscapeRight");
    // Nor is a real mouse to be a finger too.
    #[cfg(target_os = "android")]
    sb4_sdl::hint(c"SDL_MOUSE_TOUCH_EVENTS", c"0");
    if options.background {
        sb4_sdl::hint(c"SDL_WINDOW_ACTIVATE_WHEN_SHOWN", c"0");
    }
    sb4_sdl::init(sb4_sdl::INIT_VIDEO)?;
    if let Err(e) = sb4_look::monitors::read_through_sdl() {
        eprintln!("[window] {e}");
    }
    let display = &options.display;
    let chosen = chosen_display(display);
    let mut mode = display.window_mode;
    let fullscreen = match (mode, chosen) {
        (WindowMode::Fullscreen, Some(id)) => closest_mode(id, display),
        _ => None,
    };
    if mode == WindowMode::Fullscreen && fullscreen.is_none() {
        mode = WindowMode::Borderless;
    }
    let framed = mode == WindowMode::Windowed || chosen.is_none();
    let title = CString::new(options.title.as_str()).unwrap_or_default();
    // Always keep RESIZABLE enabled on Linux/Wayland so tiling compositors (Hyprland, Sway)
    // and compositor un-fullscreen shortcuts can resize the surface cleanly instead of clipping
    // to a fixed initial buffer size.
    let flags = VULKAN | HIGH_PIXEL_DENSITY | HIDDEN | RESIZABLE;
    let (init_w, init_h) = ((display.width as c_int).max(320), (display.height as c_int).max(200));
    let window = unsafe { (api.create_window)(title.as_ptr(), init_w, init_h, flags) };
    if window.is_null() {
        return Err(format!("the window could not be made: {}", sb4_sdl::error()));
    }
    OPEN.store(window, Ordering::Relaxed);
    set_icon(window);
    if framed {
        size_framed(window, chosen, display);
    } else if let Some(id) = chosen {
        cover(window, id, fullscreen.as_ref());
    }
    let size_before = pixels(window);
    let density_before = unsafe { (api.get_window_pixel_density)(window) };
    unsafe {
        (api.show_window)(window);
        (api.sync_window)(window);
    }
    // Shown, the window is on a monitor and has its density (Wayland monitors report theirs only
    // once mapped): re-apply the pixel size only if density changed and the compositor did not
    // already tile or maximize the window to a different size.
    if framed {
        let flags_now = unsafe { (api.get_window_flags)(window) };
        let density_after = unsafe { (api.get_window_pixel_density)(window) };
        if flags_now & MAXIMIZED == 0 && pixels(window) == size_before && (density_after - density_before).abs() > 0.01 {
            size_framed(window, chosen, display);
        }
    }
    let surface = surface_of(window)?;
    let user = unsafe { (api.register_events)(1) };
    if user == 0 || user == u32::MAX {
        return Err(format!("SDL has no event left for the game's own: {}", sb4_sdl::error()));
    }
    let flags = unsafe { (api.get_window_flags)(window) };
    let on = unsafe { (api.get_display_for_window)(window) };
    let driver = match surface {
        NativeWindow::Wayland { .. } => "Wayland",
        #[cfg(target_os = "android")]
        NativeWindow::Android { .. } => "Android",
        _ => "X11",
    };
    eprintln!("[window] SDL {} on {driver}, on {}", sb4_sdl::words(version), sb4_sdl::text_of(unsafe { (api.get_display_name)(on) }));
    // The desktop tells a window when it gets the focus and loses it, not that it opened without:
    // the player may be working in another program by now.
    let focused = flags & INPUT_FOCUS != 0;
    sb4_input::focus(focused);
    keep_awake(focused);
    // (What holds the game still in the background, as the player chose, goes by it too.)
    FOCUSED.with(|f| f.set(focused));
    let refresh_rate = refresh_rate(on);
    // (No device: nothing on Linux says what a screen does with HDR.)
    TOLD.with(|t| t.set(pixels(window)));
    // What a borderless or fullscreen window covers: the fullscreen mode's size, or the monitor's.
    let covers = (!framed).then(|| fullscreen.as_ref().map(|m| (m.w, m.h)).or_else(|| {
        let id = chosen?;
        let mode = unsafe { (api.get_current_display_mode)(id) };
        (!mode.is_null()).then(|| unsafe { ((*mode).w, (*mode).h) })
    })).flatten().filter(|&(w, h)| w > 0 && h > 0).map(|(w, h)| (w as u32, h as u32));
    let made = finish_create(&options, Platform { window, surface, user, covers }, framed, fullscreen.is_some(), refresh_rate, "")?;
    Ok((Display { aspect: made.aspect, refresh_rate, vr: made.vr }, made.sink))
}

/// Android: the app left the screen (see `handle`).
#[cfg(target_os = "android")]
fn leave_the_screen() {
    if let Some(host) = with_app(|app| app.menu.host.clone()).flatten() {
        host.before_background(&mut || {
            with_app(App::draw_pending);
        });
    }
    with_app(|app| {
        app.menu.suspend(true);
        app.menu.save(app.vr.as_mut());
        app.renderer.save_pipelines();
    });
}

/// Handles one of SDL's events, or one of the game's own (`user`).
fn handle(event: &Event, user: u32) {
    let kind = event.kind();
    match kind {
        event::QUIT | event::WINDOW_CLOSE_REQUESTED => shutdown(0),
        k if k == user => match event.i32(20) {
            FRAMES => {
                with_app(App::draw_pending);
            }
            EXIT => shutdown(event.u64(24) as i64 as i32),
            SETTLE => {
                settle_now();
            }
            PLACE => {
                // Busy further up the stack: again later.
                if with_app(App::place).is_none() && APP.with(|app| app.try_borrow_mut().is_err()) {
                    wake(Wake::Place);
                }
            }
            _ => shutdown(0),
        },
        event::TEXT_INPUT => {
            // SDL_TextInputEvent's `text` @24, which only lasts until the next event.
            let text = event.u64(24) as *const c_char;
            sb4_sdl::text_of(text).chars().for_each(super::typing::letter);
        }
        // (Only the player's closing it: when it is stopped from here, it is no longer waited for.)
        event::SCREEN_KEYBOARD_HIDDEN if TYPING.with(|t| t.get()) => super::typing::put_away(),
        event::DROP_FILE => {
            // SDL_DropEvent's `data`: the file's name, which only lasts until the next event.
            let name = event.u64(40) as *const c_char;
            if !name.is_null() {
                super::dropped::file(unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy().into_owned().into());
            }
        }
        // (A phone turned to its other side is as large, but its camera is at the other end.)
        event::WINDOW_RESIZED | event::WINDOW_PIXEL_SIZE_CHANGED | event::WINDOW_DISPLAY_SCALE_CHANGED | event::WINDOW_SAFE_AREA_CHANGED => {
            if !UNSEEN.with(|u| u.get()) {
                with_app(|app| {
                    let size = app.platform.client_size();
                    if size != (0, 0) {
                        tell_size(app, size);
                    }
                });
            }
        }
        event::WINDOW_ENTER_FULLSCREEN | event::WINDOW_LEAVE_FULLSCREEN => {
            let entered = kind == event::WINDOW_ENTER_FULLSCREEN;
            with_app(|app| {
                // (Moving a borderless window to another monitor leaves fullscreen and enters it
                // again, both told after it is done: what it covers stays, unless it is still out.)
                if !entered && unsafe { (api().get_window_flags)(app.platform.window) } & FULLSCREEN == 0 {
                    app.covers = None;
                }
                if !UNSEEN.with(|u| u.get()) {
                    let size = app.platform.client_size();
                    if size != (0, 0) {
                        tell_size(app, size);
                    }
                }
                app.follow_monitor();
            });
        }
        // Nothing is shown while nothing can be seen (a Wayland compositor holds a window's
        // pictures back meanwhile). Minimised or hidden, the window has no size, as on Windows.
        event::WINDOW_MINIMIZED | event::WINDOW_HIDDEN => {
            let was_unseen = UNSEEN.with(|u| u.replace(true));
            with_app(|app| {
                app.renderer.set_unseen(true);
                tell_size(app, (0, 0));
            });
            // Android: once this is handled SDL holds this thread until the app is back, and the
            // system may end the program before it is: a save being written is finished first,
            // the game held still, and what must outlive it written.
            #[cfg(target_os = "android")]
            if !was_unseen {
                leave_the_screen();
            }
            #[cfg(not(target_os = "android"))]
            let _ = was_unseen;
        }
        // Covered whole, or on a workspace that does not show: it keeps its swapchain, to be
        // there again at once.
        event::WINDOW_OCCLUDED => {
            UNSEEN.with(|u| u.set(true));
            with_app(|app| app.renderer.set_unseen(true));
        }
        event::WINDOW_RESTORED | event::WINDOW_SHOWN | event::WINDOW_EXPOSED | event::WINDOW_MAXIMIZED => {
            // Android: the surface the window had went as the app left the screen, and it has
            // another now; while it has none yet nothing can be shown, and a later one of these
            // events tells of it.
            #[cfg(target_os = "android")]
            if UNSEEN.with(|u| u.get()) {
                let taken = with_app(|app| {
                    let surface = surface_of(app.platform.window).ok()?;
                    app.platform.surface = surface;
                    app.renderer.set_window(surface);
                    app.menu.suspend(false);
                    Some(())
                });
                if taken.flatten().is_none() {
                    return;
                }
            }
            let was_unseen = UNSEEN.with(|u| u.replace(false));
            with_app(|app| {
                if was_unseen {
                    app.renderer.set_unseen(false);
                }
                // (Its size may have changed unseen, or during compositor tiling/configure.)
                let size = app.platform.client_size();
                if size != (0, 0) {
                    tell_size(app, size);
                }
            });
        }
        event::WINDOW_FOCUS_GAINED | event::WINDOW_FOCUS_LOST => {
            let focused = kind == event::WINDOW_FOCUS_GAINED;
            keep_awake(focused);
            focus(focused);
            sync_cursor();
        }
        event::WINDOW_MOUSE_LEAVE => {
            mouse_leave();
            sync_cursor();
        }
        // The monitors changed, or the window is on another: they are read again; a window that
        // covers one covers it as it is now (or the primary one, if it has gone); and the
        // refresh rate is taken up.
        event::DISPLAY_FIRST..=event::DISPLAY_LAST | event::WINDOW_DISPLAY_CHANGED => {
            if let Err(e) = sb4_look::monitors::read_through_sdl() {
                eprintln!("[window] {e}");
            }
            with_app(|app| {
                if kind != event::WINDOW_DISPLAY_CHANGED
                    && let Some(covers) = app.covers.clone()
                    && let Some(id) = chosen_display(&covers)
                    && unsafe { (api().get_display_for_window)(app.platform.window) } != id
                {
                    cover(app.platform.window, id, None);
                }
                app.follow_monitor();
            });
        }
        event::KEY_DOWN | event::KEY_UP => {
            // SDL_KeyboardEvent: scancode @24 (a USB usage), down @36, repeat @37.
            #[cfg(target_os = "android")]
            if event.u32(24) == ANDROID_BACK {
                if event.u8(36) != 0 && event.u8(37) == 0 {
                    toggle_menu();
                }
                return;
            }
            if let Some(key) = sb4_input::scancode::usb(event.u32(24)) {
                key_event(key, event.u8(36) != 0, event.u8(37) != 0);
            }
        }
        // Each finger on Android's screen: the controls over the picture and the pointer are theirs.
        #[cfg(target_os = "android")]
        event::FINGER_DOWN | event::FINGER_MOTION | event::FINGER_UP | event::FINGER_CANCELED => {
            let did = match kind {
                event::FINGER_DOWN => touch::Did::Land,
                event::FINGER_MOTION => touch::Did::Move,
                event::FINGER_UP => touch::Did::Lift,
                _ => touch::Did::Cancel,
            };
            let finger = event.finger();
            let (w, h) = pixels(OPEN.load(Ordering::Relaxed));
            if touch::finger(finger.id, did, [finger.at[0] * w as f32, finger.at[1] * h as f32]) {
                toggle_menu();
            }
        }
        // SDL also makes the first finger a mouse, and a pen both a finger and a mouse (`which` @20
        // tells): the settings menu's alone.
        #[cfg(target_os = "android")]
        event::MOUSE_MOTION if event.u32(20) >= event::PEN_MOUSE && !fingers_are_the_mouse() => {}
        event::MOUSE_MOTION => {
            // SDL_MouseMotionEvent: x @28, y @32, in the window's units.
            let (size, x, y) = pixel_point(event.f32(28), event.f32(32));
            mouse_move((x, y), size);
            sync_cursor();
        }
        event::MOUSE_BUTTON_DOWN | event::MOUSE_BUTTON_UP => {
            use sb4_settings::MouseButton;
            // SDL_MouseButtonEvent: button @24 (1 left, 2 middle, 3 right, 4 and 5 the side
            // buttons), down @25, x @28, y @32.
            let down = kind == event::MOUSE_BUTTON_DOWN;
            let button = match event.u8(24) {
                1 => MouseButton::Left,
                2 => MouseButton::Middle,
                3 => MouseButton::Right,
                4 => MouseButton::Extra1,
                5 => MouseButton::Extra2,
                _ => return,
            };
            // (SDL holds on to the mouse while a button is held, so the release outside the
            // window comes too.)
            let (size, x, y) = pixel_point(event.f32(28), event.f32(32));
            // (One that went down in the settings menu is let go wherever it is.)
            #[cfg(target_os = "android")]
            if event.u32(20) >= event::PEN_MOUSE && !fingers_are_the_mouse() && (down || !mouse_held(button)) {
                return;
            }
            mouse_button(button, down, (x, y), size);
        }
        event::MOUSE_WHEEL => {
            // SDL_MouseWheelEvent: y @28 (turned away from the player is up), direction @32
            // (1: the desktop turns it round).
            let turned = if event.u32(32) == 1 { -event.f32(28) } else { event.f32(28) };
            wheel(turned);
        }
        _ => {}
    }
}

/// A point in the window's units → the window's size in pixels, and the pixel.
fn pixel_point(x: f32, y: f32) -> ((u32, u32), i32, i32) {
    let window = OPEN.load(Ordering::Relaxed);
    let density = unsafe { (api().get_window_pixel_density)(window) };
    let density = if density > 0.0 { density } else { 1.0 };
    (pixels(window), (x * density).floor() as i32, (y * density).floor() as i32)
}

/// Notes how much room there is on the phone's screen, `size` pixels large.
#[cfg(target_os = "android")]
fn look_at_room(window: SdlWindow, size: (u32, u32)) {
    if size == (0, 0) {
        return;
    }
    let scale = unsafe { (api().get_window_display_scale)(window) };
    let density = unsafe { (api().get_window_pixel_density)(window) };
    let density = if density > 0.0 { density } else { 1.0 };
    let mut safe = Rect::default();
    let clear = if unsafe { (api().get_window_safe_area)(window, &mut safe) } && safe.w > 0 && safe.h > 0 {
        [safe.x, safe.y, safe.x + safe.w, safe.y + safe.h].map(|edge| (edge as f32 * density).round() as i32)
    } else {
        [0, 0, size.0 as i32, size.1 as i32]
    };
    on_a_phone(Screen { pixels: size, scale: if scale > 0.0 { scale } else { 1.0 }, clear });
}

/// Tells the renderer the window's size in pixels.
fn tell_size(app: &mut App, size: (u32, u32)) {
    #[cfg(target_os = "android")]
    look_at_room(app.platform.window, size);
    if TOLD.with(|t| t.get()) == size {
        return;
    }
    TOLD.with(|t| t.set(size));
    app.renderer.resize(size.0, size.1);
}

/// Hides the system's cursor where the game draws its own over the picture, and shows it again
/// otherwise (also while the window does not have the focus). SDL is asked only when that
/// changes.
fn sync_cursor() {
    let hidden = cursor_hidden();
    if CURSOR_HIDDEN.with(|h| h.replace(hidden)) == hidden {
        return;
    }
    unsafe {
        if hidden {
            (api().hide_cursor)();
        } else {
            (api().show_cursor)();
        }
    }
}

/// Whether what is open hears fingers as the mouse SDL also makes of them.
#[cfg(target_os = "android")]
fn fingers_are_the_mouse() -> bool {
    MENU_SHOWN.with(|m| m.get()) || crate::coop_panel::list_held()
}

/// Asks SDL for the letters typed while something takes them. SDL is asked only when that changes.
fn sync_typing() {
    let wanted = super::typing::wanted();
    if TYPING.with(|t| t.replace(wanted)) == wanted {
        return;
    }
    let window = OPEN.load(Ordering::Relaxed);
    unsafe {
        if wanted {
            let area = super::typing::field().map(|field| field_area(window, field));
            (api().set_text_input_area)(window, area.as_ref().map_or(std::ptr::null(), |area| area), 0);
            (api().start_text_input)(window);
        } else {
            (api().stop_text_input)(window);
        }
    }
}

/// Where a row of text is, in the window's units: the keyboard on the screen is kept off it.
fn field_area(window: SdlWindow, field: egui::Rect) -> Rect {
    let density = unsafe { (api().get_window_pixel_density)(window) }.max(0.1);
    let [min, max] = [field.min, field.max].map(|at| super::page_pixel(pixels(window), at.into()).map(|v| (v / density) as c_int));
    Rect { x: min[0], y: min[1], w: max[0] - min[0], h: max[1] - min[1] }
}

/// The text on the clipboard.
pub(super) fn clipboard() -> Option<String> {
    let text = unsafe { (api().get_clipboard_text)() };
    let read = sb4_sdl::text_of(text);
    unsafe { (api().free)(text.cast()) };
    (!read.is_empty()).then_some(read)
}

/// Puts a text on the clipboard.
pub(super) fn set_clipboard(text: &str) {
    if let Ok(text) = std::ffi::CString::new(text) {
        unsafe { (api().set_clipboard_text)(text.as_ptr()) };
    }
}

/// The game's own event's type.
fn user_event() -> u32 {
    WINDOW.get().map_or(0, |(user, _)| *user)
}

pub struct Display {
    aspect: f64,
    refresh_rate: Option<u32>,
    /// Played in a VR headset.
    vr: bool,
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

    /// Runs the window until it is closed, then exits the process: handles events, and between
    /// them draws frames between game frames while there are any to draw.
    pub fn run(self) -> ! {
        run(self.vr)
    }
}

/// The window thread's sleeps end as exactly as the system's timers allow (by default a sleep
/// may end 50 millionths of a second late, so that wakes can be gathered): it sleeps the last
/// part of a millisecond before each frame is due.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn exact_sleeps() {
    // SAFETY: the call only sets how exactly the calling thread's sleeps end, in nanoseconds.
    unsafe {
        libc::prctl(libc::PR_SET_TIMERSLACK, 1 as libc::c_ulong);
    }
}

fn run(vr: bool) -> ! {
    let api = api();
    let user = user_event();
    let mut event = Event::new();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    exact_sleeps();
    if vr {
        run_vr(user);
    }
    loop {
        let pumping = sb4_perf::timing();
        let began = Instant::now();
        // The tick has its turn at least every `MESSAGES_EVERY`.
        let mut cut = false;
        while unsafe { (api.poll_event)(&mut event) } {
            handle(&event, user);
            if began.elapsed() >= MESSAGES_EVERY {
                cut = true;
                break;
            }
        }
        // With the frames drawn from events in it: long means a frame with much to load, or
        // the desktop holding the thread up.
        sb4_perf::slow_over("window messages handled", pumping, Duration::from_millis(50));
        let ticking = sb4_perf::timing();
        let wait = with_app(App::tick).flatten();
        // The tick opens and closes the settings menu, which has the system's cursor.
        sync_cursor();
        sync_typing();
        sb4_perf::slow_over("window tick", ticking, Duration::from_millis(50));
        // Events left waiting: not waited for.
        if cut {
            continue;
        }
        let waited = match wait {
            // Frames waiting with no event to draw them by (see `App::draw_pending`): never
            // waited for.
            None if waiting() > 0 => {
                wake(Wake::Frames);
                false
            }
            // Nothing to draw until the game's next frame, which comes as an event. (Woken at
            // least every second all the same, should an event be missed.)
            None => wait_for_event(api, &mut event, Duration::from_secs(1)),
            // Whole milliseconds are waited for SDL's events; the rest by the loop itself.
            Some(wait) if wait >= Duration::from_millis(1) => wait_for_event(api, &mut event, Duration::from_millis(wait.as_millis() as u64)),
            // (Slept, not turned round the loop at full speed: each turn is a whole step of the
            // menu and the window's state, for up to a millisecond before every frame. The
            // thread's sleeps are as exact as the system's timers: see `exact_sleeps`.)
            Some(wait) if !wait.is_zero() => {
                std::thread::sleep(wait);
                false
            }
            Some(_) => false,
        };
        if waited {
            handle(&event, user);
        }
    }
}

/// VR: handles events, and draws a frame each time the headset wants one (waiting on the
/// runtime sets the pace); while it shows nothing, waits for events a little.
fn run_vr(user: u32) -> ! {
    let api = api();
    let mut event = Event::new();
    loop {
        let began = Instant::now();
        while unsafe { (api.poll_event)(&mut event) } {
            handle(&event, user);
            if began.elapsed() >= VR_MESSAGES_EVERY {
                break;
            }
        }
        // Quitting and failing release the app, so they come after it is let go.
        match with_app(App::vr_frame) {
            Some(VrStep::Drew) => {
                sync_cursor();
                sync_typing();
            }
            Some(VrStep::Exit) => shutdown(0),
            Some(VrStep::Failed(e)) => fail(e),
            Some(VrStep::Idle) | None => {
                if unsafe { (api.wait_event_timeout)(&mut event, 10) } {
                    handle(&event, user);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_games_own_event_carries_its_kind_and_exit_code() {
        let mut event = Event::new();
        event.0[0..4].copy_from_slice(&0x8000u32.to_ne_bytes());
        event.0[20..24].copy_from_slice(&EXIT.to_ne_bytes());
        event.0[24..32].copy_from_slice(&i64::from(-3).to_ne_bytes());
        assert_eq!((event.kind(), event.i32(20), event.u64(24) as i64 as i32), (0x8000, EXIT, -3));
    }

    #[test]
    fn a_window_centred_on_a_display_names_it() {
        assert_eq!(centred_on(2) as u32, 0x2FFF_0002);
    }
}
