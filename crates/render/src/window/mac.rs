//! The macOS back end of the game window: a winit window, pumped from the process's main thread
//! (which AppKit needs), with a `CAMetalLayer` on its view for Vulkan to draw on (through
//! MoltenVK). It turns winit's events into the parent module's input functions and wakes. What
//! is drawn, and the input's meaning, is in the parent module.

use super::{APP, App, FOCUSED, MODAL, Placed, Wake, WindowShape, cursor_hidden, finish_create, focus, key_event, mouse_button, mouse_leave, mouse_move};
use super::{settle_now, shutdown, waiting, wheel, with_app};
use crate::gpu::NativeWindow;
use crate::Options;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::sel;
use objc2_app_kit::{NSApplication, NSPasteboard, NSPasteboardTypeString, NSScreen, NSView};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
use objc2_quartz_core::{CAAutoresizingMask, CAMetalLayer, CATransaction};
use sb4_gx::FrameSink;
use sb4_settings::{DisplaySettings, Key, WindowMode};
use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, StartCause, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::monitor::MonitorHandle;
use winit::platform::macos::{EventLoopBuilderExtMacOS, MonitorHandleExtMacOS};
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Fullscreen, Window, WindowId};

/// How long the first window may take to appear before the game gives up on it.
const OPENS_WITHIN: Duration = Duration::from_secs(10);

/// How long the window may take to settle on its monitor's size when it goes fullscreen (the
/// system slides it into a space of its own, which takes about a second).
const FULLSCREEN_WITHIN: Duration = Duration::from_millis(2500);

/// How long a window that opens in front may take to get the keyboard focus.
const FOCUSED_WITHIN: Duration = Duration::from_millis(500);

/// How often the monitors are looked at for a change (winit has no event for one).
const MONITORS_EVERY: Duration = Duration::from_secs(1);

/// Pixels a trackpad scrolls, in logical points, for what a notch of a mouse wheel does.
const POINTS_PER_NOTCH: f64 = 40.0;

/// The title bar's height in points, where the window has none to measure yet.
const TITLE_BAR: f64 = 28.0;

/// What the parent module asks of the window: its winit window and the layer drawn on. Every
/// method is for the window's own thread (the process's main one).
pub(super) struct Platform {
    shell: Rc<Shell>,
}

/// The window and what is kept for it. Shared by the [`Platform`], which the app holds, and the
/// event handler, which the [`Display`] holds. Dropped, the window goes after the renderer (the
/// app, which holds a `Platform`, is dropped first) and takes the layer with it.
struct Shell {
    window: Window,
    /// What Vulkan draws on, a sublayer of the window's view (which keeps it).
    layer: Retained<CAMetalLayer>,
    /// What other threads wake the window by (see [`wake`]).
    proxy: EventLoopProxy<Wake>,
    /// The window is hidden behind others or on another space: nothing is drawn.
    occluded: Cell<bool>,
    /// What of that the renderer was last told (see [`Shell::tell_renderer`]).
    unseen: Cell<bool>,
    /// The system's cursor is hidden now (see [`Shell::sync_cursor`]).
    cursor_hidden: Cell<bool>,
    /// The player left fullscreen with the keyboard: the window is not put back over its monitor
    /// when the desktop changes, until the settings menu asks for it.
    windowed_by_player: Cell<bool>,
    /// The size the renderer was last told, in pixels.
    drawn_at: Cell<(u32, u32)>,
    /// The window's size changed since the renderer was told (see [`Shell::tell_renderer`]).
    size_changed: Cell<bool>,
}

impl Shell {
    fn new(window: Window, proxy: EventLoopProxy<Wake>) -> Result<Shell, String> {
        let handle = window.window_handle().map_err(|e| format!("get the window's view: {e}"))?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return Err("the window is not an AppKit window".into());
        };
        // SAFETY: winit says the view lives as long as its window; this takes a reference of its own.
        let view: Retained<NSView> = unsafe { Retained::retain(handle.ns_view.as_ptr().cast()) }.ok_or("the window has no view")?;
        // SAFETY: on the main thread (the window exists), where views and layers are used.
        let layer = unsafe {
            view.setWantsLayer(true);
            let layer = CAMetalLayer::new();
            layer.setAutoresizingMask(CAAutoresizingMask::kCALayerWidthSizable | CAAutoresizingMask::kCALayerHeightSizable);
            view.layer().ok_or("the view has no layer")?.addSublayer(&layer);
            layer
        };
        let shell = Shell {
            window,
            layer,
            proxy,
            occluded: Cell::new(false),
            unseen: Cell::new(false),
            cursor_hidden: Cell::new(false),
            windowed_by_player: Cell::new(false),
            drawn_at: Cell::new((0, 0)),
            size_changed: Cell::new(false),
        };
        shell.fit_layer();
        shell.drawn_at.set(shell.client_size());
        Ok(shell)
    }

    /// The size of what is drawn on, in pixels.
    fn client_size(&self) -> (u32, u32) {
        let PhysicalSize { width, height } = self.window.inner_size();
        (width, height)
    }

    /// Makes the layer as large as the view and as sharp as the window's screen: Vulkan reads the
    /// size of its surface from the layer's bounds and scale, and the pictures it presents are
    /// the drawable's size, which is the view's in pixels.
    fn fit_layer(&self) {
        let scale = self.window.scale_factor();
        let (width, height) = self.client_size();
        let points = CGSize { width: f64::from(width) / scale, height: f64::from(height) / scale };
        // SAFETY: on the main thread; the transaction keeps the change from being animated.
        unsafe {
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            self.layer.setFrame(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: points });
            self.layer.setContentsScale(scale);
            self.layer.setDrawableSize(CGSize { width: f64::from(width), height: f64::from(height) });
            CATransaction::commit();
        }
    }

    /// Tells the renderer the window's size, and whether anything of it shows, where that has changed
    /// and the app is not busy: where it is, they wait for the next call (the main loop makes one
    /// each pass), so that neither is lost.
    fn tell_renderer(&self) {
        // (Covered whole, no picture is asked of the layer: the system may hold a hidden one's back,
        // and the wait would hold up the game with it.)
        let unseen = self.occluded.get();
        if unseen != self.unseen.get() && with_app(|app| app.see(unseen)).is_some() {
            self.unseen.set(unseen);
        }
        if !self.size_changed.get() {
            return;
        }
        let (width, height) = self.client_size();
        if (width, height) == self.drawn_at.get() {
            self.size_changed.set(false);
        } else if with_app(|app| app.renderer.resize(width, height)).is_some() {
            self.drawn_at.set((width, height));
            self.size_changed.set(false);
        }
    }

    /// Hides the system's cursor where the game draws its own over the picture, and shows it
    /// again otherwise (also when the window does not have the focus: hiding it is for the whole
    /// screen). It is asked only when that changes.
    fn sync_cursor(&self) {
        let hidden = cursor_hidden() && self.window.has_focus();
        if hidden != self.cursor_hidden.replace(hidden) {
            self.window.set_cursor_visible(!hidden);
        }
    }

    /// Keeps the screen on and the Mac awake while the game is played (its window has the
    /// focus), or lets them go.
    fn keep_awake(&self, playing: bool) {
        power::keep_awake(playing);
    }

    /// Switches between the window and fullscreen on its monitor, as Ctrl+Cmd+F does in other
    /// programs. A fullscreen game that has switched its monitor's mode gives the desktop's mode
    /// back for the window, and takes its own again in fullscreen.
    fn toggle_fullscreen(&self) {
        if self.window.fullscreen().is_some() {
            self.windowed_by_player.set(true);
            self.window.set_fullscreen(None);
            fullscreen::want(false);
        } else {
            self.windowed_by_player.set(false);
            fullscreen::want(true);
            self.window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
    }

    /// The display number of the monitor the window is on (see [`Platform::monitor_device`]).
    fn device(&self) -> String {
        self.window.current_monitor().map_or_else(String::new, |m| m.native_id().to_string())
    }

    /// What the desktop is made of, to see it change: for each monitor, its identity, size,
    /// place and scale.
    fn desktop(&self) -> Vec<(u32, (u32, u32), (i32, i32), u32)> {
        let mut monitors: Vec<_> = self
            .window
            .available_monitors()
            .map(|m| (m.native_id(), (m.size().width, m.size().height), (m.position().x, m.position().y), (m.scale_factor() * 1000.0) as u32))
            .collect();
        monitors.sort();
        monitors
    }
}

impl Platform {
    /// The size of what is drawn on, in pixels.
    pub(super) fn client_size(&self) -> (u32, u32) {
        self.shell.client_size()
    }

    /// The player has the window minimised or out of sight: nothing is drawn.
    pub(super) fn is_minimised(&self) -> bool {
        self.shell.window.is_minimized().unwrap_or(false) || self.shell.occluded.get()
    }

    pub(super) fn set_title(&self, title: &str) {
        self.shell.window.set_title(title);
    }

    /// Takes the window off the screen (the program is ending).
    pub(super) fn hide(&self) {
        self.shell.window.set_visible(false);
    }

    /// The monitor's name for the HDR query: its display number, which the monitor list has as its
    /// `device`. None where the window has no monitor, which the query takes as the primary one.
    pub(super) fn monitor_device(&self) -> String {
        self.shell.device()
    }

    /// The refresh rate of the monitor the window is on now, in Hz, if the system says.
    pub(super) fn refresh_rate(&self) -> Option<u32> {
        self.shell.window.current_monitor().and_then(|m| refresh_rate(&m))
    }

    /// Puts the window where `display` says, as far as a running game can, in the way its `shape`
    /// asks (see [`super::App::place`]): a framed window takes the new size, in the middle of the
    /// chosen monitor's visible area; a borderless one covers that monitor as it is; a fullscreen
    /// one switches that monitor to the settings' mode (see [`fullscreen`]) and covers it, the
    /// desktop's mode going back on a monitor it leaves. `None` where no monitor is found.
    pub(super) fn place(&self, shape: WindowShape, display: &DisplaySettings) -> Option<Placed> {
        let window = &self.shell.window;
        let monitor = chosen_monitor(window.available_monitors(), window.primary_monitor().or_else(|| window.current_monitor()), display)?;
        let covers = match shape {
            WindowShape::Framed => {
                if window.fullscreen().is_some() {
                    window.set_fullscreen(None);
                }
                window.set_maximized(false);
                put_in_frame(window, &monitor, display.width, display.height);
                false
            }
            WindowShape::Covering => {
                self.shell.windowed_by_player.set(false);
                window.set_fullscreen(Some(Fullscreen::Borderless(Some(monitor.clone()))));
                true
            }
            WindowShape::Fullscreen => {
                self.shell.windowed_by_player.set(false);
                fullscreen::switch(&monitor, display, window.has_focus());
                window.set_fullscreen(Some(Fullscreen::Borderless(Some(monitor.clone()))));
                !fullscreen::is_held()
            }
        };
        Some(Placed { monitor: monitor.name().unwrap_or_else(|| monitor.native_id().to_string()), covers })
    }

    /// What the renderer makes its Vulkan surface from. The layer lives as long as the window,
    /// which the app holds.
    pub(super) fn native_window(&self) -> NativeWindow {
        self.shell.fit_layer();
        NativeWindow::Metal { layer: Retained::as_ptr(&self.shell.layer).cast_mut().cast() }
    }

    /// Lets other threads reach this window, through [`wake`] and [`window_thread`]. Called once,
    /// on the window's thread.
    pub(super) fn register(&self) {
        let _ = WINDOW.set((Mutex::new(self.shell.proxy.clone()), std::thread::current().id()));
    }
}

/// The window's wake-up, and the thread that owns the window, once it exists.
static WINDOW: OnceLock<(Mutex<EventLoopProxy<Wake>>, std::thread::ThreadId)> = OnceLock::new();

/// Asks the window's thread to do what `w` says, from any thread (it is sent as a user event,
/// which also wakes the loop). Does nothing before the window is registered.
pub(super) fn wake(w: Wake) {
    let Some((proxy, _)) = WINDOW.get() else { return };
    let _ = proxy.lock().unwrap_or_else(|e| e.into_inner()).send_event(w);
}

/// The thread that owns the window, once it is registered.
pub(super) fn window_thread() -> Option<std::thread::ThreadId> {
    WINDOW.get().map(|(_, thread)| *thread)
}

/// Gives the monitor its desktop display mode back if the game switched it, and lets go of the
/// claim that keeps the screen awake. (A game that ends without this, by a crash, has the mode
/// given back by the system: see [`fullscreen`].)
pub(super) fn leave_fullscreen() {
    fullscreen::leave();
    power::keep_awake(false);
}

/// The text on the clipboard.
pub(super) fn clipboard() -> Option<String> {
    // SAFETY: the pasteboard is read on the window's own thread, the process's main one.
    let text = unsafe { NSPasteboard::generalPasteboard().stringForType(NSPasteboardTypeString) };
    text.map(|text| text.to_string())
}

/// Puts a text on the clipboard.
pub(super) fn set_clipboard(text: &str) {
    // SAFETY: the pasteboard is used on the window's own thread, the process's main one.
    unsafe {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        board.setString_forType(&objc2_foundation::NSString::from_str(text), NSPasteboardTypeString);
    }
}

/// Ends the process at once, telling none of its libraries (see `shutdown`): nothing registered
/// to run at the end runs, MoltenVK's among them.
pub(super) fn end_now(code: i32) {
    // SAFETY: the process ends; nothing runs after it.
    unsafe { libc::_exit(code) }
}

/// The monitor's refresh rate in whole Hz, if the system says.
fn refresh_rate(monitor: &MonitorHandle) -> Option<u32> {
    monitor.refresh_rate_millihertz().map(|mhz| (mhz + 500) / 1000).filter(|&hz| hz > 1)
}

/// The monitor the settings choose, found among winit's by its display id (see the monitor list's
/// `device`): the list of the look crate says which one the settings mean. Where the list does
/// not have it (or is empty), the primary monitor.
fn chosen_monitor(monitors: impl Iterator<Item = MonitorHandle>, primary: Option<MonitorHandle>, display: &DisplaySettings) -> Option<MonitorHandle> {
    let known = sb4_look::monitors::enumerate();
    let pairs: Vec<(&str, &str)> = known.iter().map(|m| (m.id.as_str(), m.device.as_str())).collect();
    let device = known.get(display.choose_monitor(&pairs)).and_then(|m| m.device.parse::<u32>().ok());
    let monitors: Vec<MonitorHandle> = monitors.collect();
    device.and_then(|id| monitors.iter().find(|m| m.native_id() == id).cloned()).or(primary).or_else(|| monitors.into_iter().next())
}

/// The part of a monitor that windows can use, without the menu bar and the Dock: its place in
/// points from the top left of the desktop, and its size in points.
fn visible_area(monitor: &MonitorHandle) -> (f64, f64, f64, f64) {
    let scale = monitor.scale_factor();
    let (x, y) = (f64::from(monitor.position().x) / scale, f64::from(monitor.position().y) / scale);
    let (w, h) = (f64::from(monitor.size().width) / scale, f64::from(monitor.size().height) / scale);
    let Some(screen) = monitor.ns_screen() else { return (x, y, w, h) };
    // SAFETY: winit gives the monitor's NSScreen, which it keeps alive; read on the main thread.
    let (frame, visible) = unsafe {
        let screen = &*screen.cast::<NSScreen>();
        (screen.frame(), screen.visibleFrame())
    };
    // (The system counts up from the bottom left, so the top's distance is from the other side.)
    let left = visible.origin.x - frame.origin.x;
    let top = (frame.origin.y + frame.size.height) - (visible.origin.y + visible.size.height);
    (x + left, y + top, visible.size.width, visible.size.height)
}

/// Where a framed window with `picture` pixels inside goes on a monitor: its inner size in
/// points, kept to what fits in the `visible` area under a title bar `bar` points high, and its
/// place from the desktop's top left, the whole frame in the middle of the area.
fn framed_rect(visible: (f64, f64, f64, f64), bar: f64, scale: f64, picture: (u32, u32)) -> ((f64, f64), (f64, f64)) {
    let (x, y, w, h) = visible;
    let inner = ((f64::from(picture.0) / scale).min(w), (f64::from(picture.1) / scale).min((h - bar).max(1.0)));
    ((x + (w - inner.0) / 2.0, y + (h - inner.1 - bar) / 2.0), inner)
}

/// Puts a framed window, with the settings' size in pixels inside it, in the middle of the
/// monitor's visible area.
fn put_in_frame(window: &Window, monitor: &MonitorHandle, width: u32, height: u32) {
    let scale = window.scale_factor();
    let frame = window.outer_size().height.saturating_sub(window.inner_size().height);
    let bar = if frame > 0 { f64::from(frame) / scale } else { TITLE_BAR };
    let (at, inner) = framed_rect(visible_area(monitor), bar, monitor.scale_factor(), (width, height));
    window.set_outer_position(LogicalPosition::new(at.0, at.1));
    let _ = window.request_inner_size(LogicalSize::new(inner.0, inner.1));
}

/// What the window is made from, and what the player asked for.
struct Plan {
    title: String,
    display: DisplaySettings,
    /// The window opens behind the others and without the focus.
    background: bool,
    proxy: EventLoopProxy<Wake>,
}

/// Makes the window, hidden, puts it where the settings say and shows it. Fullscreen (and
/// borderless) is asked for at the end and takes a moment: the caller waits for it.
fn open_window(event_loop: &ActiveEventLoop, plan: &Plan) -> Result<Shell, String> {
    let attributes = Window::default_attributes()
        .with_title(plan.title.clone())
        .with_visible(false)
        .with_active(!plan.background)
        .with_inner_size(LogicalSize::new(640.0, 480.0));
    let window = event_loop.create_window(attributes).map_err(|e| format!("create the window: {e}"))?;
    let shell = Shell::new(window, plan.proxy.clone())?;
    let monitor = chosen_monitor(event_loop.available_monitors(), event_loop.primary_monitor(), &plan.display);
    // Fullscreen switches the monitor first, so that the window is laid out on it as the game
    // will have it. Where the monitor has no such mode, the window covers it as it is.
    if plan.display.window_mode == WindowMode::Fullscreen
        && let Some(monitor) = &monitor
    {
        fullscreen::switch(monitor, &plan.display, true);
    }
    // The size the window goes back to from fullscreen: the settings' own.
    if let Some(monitor) = &monitor {
        put_in_frame(&shell.window, monitor, plan.display.width, plan.display.height);
    }
    shell.window.set_visible(true);
    if plan.display.window_mode != WindowMode::Windowed {
        shell.window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
    }
    Ok(shell)
}

/// Takes winit's events and passes them on as the parent module wants them.
struct Handler {
    plan: Plan,
    shell: Option<Rc<Shell>>,
    /// Why there is no window.
    failed: Option<String>,
    modifiers: ModifiersState,
    /// The cursor's last place in the window, in pixels (a button has none of its own).
    cursor: (i32, i32),
    /// What a trackpad scrolled that is not a notch yet.
    scrolled: f32,
    /// The monitors as last looked at, and when (see [`Handler::follow_desktop`]). `None` until the
    /// game runs: while the window is being made, nothing is drawn from the event loop.
    desktop: Option<Desktop>,
}

/// When the monitors were last looked at, and what they were.
type Desktop = (Instant, Vec<(u32, (u32, u32), (i32, i32), u32)>);

impl Handler {
    fn new(plan: Plan) -> Handler {
        Handler { plan, shell: None, failed: None, modifiers: ModifiersState::empty(), cursor: (0, 0), scrolled: 0.0, desktop: None }
    }

    /// Looks at the desktop, about once a second: a window that covers a monitor covers it again
    /// as the desktop is now (the monitor may have another size, or have gone). The screens' HDR
    /// is read then too: AppKit answers only here, on the main thread, and the thread that asks
    /// the system about the window's screen (see `ScreenWatch`) is given what was read.
    fn follow_desktop(&mut self, shell: &Shell) {
        let Some(seen) = &mut self.desktop else { return };
        if seen.0.elapsed() < MONITORS_EVERY {
            return;
        }
        seen.0 = Instant::now();
        sb4_look::hdr::refresh();
        let now = shell.desktop();
        if now == seen.1 {
            return;
        }
        seen.1 = now;
        eprintln!("[window] the monitors changed");
        if !shell.windowed_by_player.get() {
            with_app(|app| {
                if app.covers.is_some() {
                    app.place();
                }
            });
        }
    }

    /// A key went down or up. What is pressed with Cmd is the system's (Cmd+Q, Cmd+H) or ours (the
    /// shortcuts below), and is not the game's; its release is, so that no key stays held.
    fn key(&mut self, shell: &Shell, event: KeyEvent) {
        let PhysicalKey::Code(code) = event.physical_key else { return };
        let down = event.state == ElementState::Pressed;
        if down && self.modifiers.super_key() {
            if !event.repeat {
                match code {
                    // F2 is a media key on a Mac keyboard unless fn is held.
                    KeyCode::Comma => {
                        key_event(Key::F2, true, false);
                        key_event(Key::F2, false, false);
                    }
                    KeyCode::KeyF if self.modifiers.control_key() => shell.toggle_fullscreen(),
                    KeyCode::KeyV => super::typing::paste(),
                    _ => {}
                }
            }
            return;
        }
        if let Some(key) = key_of(code) {
            key_event(key, down, event.repeat);
        }
        if down && !self.modifiers.control_key() {
            event.text.iter().flat_map(|text| text.chars()).for_each(super::typing::letter);
        }
    }

    /// The wheel or trackpad scrolled.
    fn scroll(&mut self, shell: &Shell, delta: MouseScrollDelta, phase: TouchPhase) {
        match delta {
            MouseScrollDelta::LineDelta(_, notches) => wheel(notches),
            MouseScrollDelta::PixelDelta(pixels) => {
                if phase == TouchPhase::Started {
                    self.scrolled = 0.0;
                }
                let notches = whole_notches(&mut self.scrolled, pixels.y as f32, shell.window.scale_factor());
                if notches != 0.0 {
                    wheel(notches);
                }
            }
        }
    }
}

impl ApplicationHandler<Wake> for Handler {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shell.is_some() || self.failed.is_some() {
            return;
        }
        match open_window(event_loop, &self.plan) {
            Ok(shell) => self.shell = Some(Rc::new(shell)),
            Err(e) => self.failed = Some(e),
        }
    }

    /// The loop wakes: if the system is in a loop of its own (the player is moving or sizing the
    /// window, or has a menu open), the main loop's ticks do not run.
    fn new_events(&mut self, _event_loop: &ActiveEventLoop, _cause: StartCause) {
        MODAL.with(|m| m.set(runloop::in_modal_mode()));
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, wake: Wake) {
        match wake {
            Wake::Frames => {
                with_app(App::draw_pending);
            }
            Wake::Exit(code) => shutdown(code),
            Wake::Settle => {
                settle_now();
            }
            // Busy further up the stack (a call that is still drawing): again later.
            Wake::Place => {
                if with_app(App::place).is_none() && APP.with(|app| app.try_borrow_mut().is_err()) {
                    self::wake(Wake::Place);
                }
            }
            Wake::Close => shutdown(0),
        }
    }

    /// Everything that had come was handled: the window follows what it brought, a frame whose time
    /// has come is drawn, and the loop sleeps until the next one's, or until anything arrives.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.desktop.is_none() {
            return;
        }
        // In a loop of the system's own (see `new_events`) frames are drawn as they come.
        if MODAL.with(|m| m.get()) {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let Some(shell) = self.shell.clone() else { return };
        shell.tell_renderer();
        shell.sync_cursor();
        self.follow_desktop(&shell);
        let ticking = sb4_perf::timing();
        let wait = with_app(App::tick).flatten();
        sb4_perf::slow_over("window tick", ticking, Duration::from_millis(50));
        event_loop.set_control_flow(match wait {
            // Frames waiting with no event to draw them by (see `App::draw_pending`): never
            // waited for.
            None if waiting() > 0 => {
                wake(Wake::Frames);
                ControlFlow::Poll
            }
            // Nothing to draw until the game's next frame, which comes as an event.
            None => ControlFlow::Wait,
            // The system's timers may be a little late: the last of a wait is spent awake.
            Some(wait) if wait >= Duration::from_millis(2) => ControlFlow::WaitUntil(Instant::now() + wait - Duration::from_millis(1)),
            Some(_) => ControlFlow::Poll,
        });
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _window: WindowId, event: WindowEvent) {
        let Some(shell) = self.shell.clone() else { return };
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => shutdown(0),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                // The player left native fullscreen with the window's button or the system's
                // menu: the desktop's mode comes back, as it does with the keyboard.
                if shell.window.fullscreen().is_none() && fullscreen::is_wanted() && !shell.windowed_by_player.get() {
                    shell.windowed_by_player.set(true);
                    fullscreen::want(false);
                }
                shell.fit_layer();
                shell.size_changed.set(true);
                shell.tell_renderer();
                // Sizing the window holds the main loop up: the picture follows from here.
                if MODAL.with(|m| m.get()) {
                    with_app(App::draw_pending);
                }
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.modifiers = ModifiersState::empty();
                }
                // A fullscreen game has the monitor in its own mode only while it is in front.
                fullscreen::activate(focused);
                shell.keep_awake(focused);
                focus(focused);
                shell.sync_cursor();
            }
            WindowEvent::Occluded(occluded) => shell.occluded.set(occluded),
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput { event, .. } => self.key(&shell, event),
            WindowEvent::DroppedFile(path) => super::dropped::file(path),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x.floor() as i32, position.y.floor() as i32);
                mouse_move(self.cursor, shell.client_size());
                shell.sync_cursor();
            }
            WindowEvent::CursorLeft { .. } => {
                mouse_leave();
                shell.sync_cursor();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(button) = mouse_button_of(button) {
                    // (The system keeps sending the mouse to the window until the button is let go.)
                    mouse_button(button, state == ElementState::Pressed, self.cursor, shell.client_size());
                }
            }
            WindowEvent::MouseWheel { delta, phase, .. } => self.scroll(&shell, delta, phase),
            WindowEvent::RedrawRequested => {
                with_app(App::draw_pending);
            }
            _ => {}
        }
    }
}

/// The game's mouse button for winit's, if it has one.
fn mouse_button_of(button: MouseButton) -> Option<sb4_settings::MouseButton> {
    Some(match button {
        MouseButton::Left => sb4_settings::MouseButton::Left,
        MouseButton::Right => sb4_settings::MouseButton::Right,
        MouseButton::Middle => sb4_settings::MouseButton::Middle,
        MouseButton::Back => sb4_settings::MouseButton::Extra1,
        MouseButton::Forward => sb4_settings::MouseButton::Extra2,
        MouseButton::Other(_) => return None,
    })
}

/// Adds `pixels` of trackpad scrolling, on a screen of `scale` pixels to the point, to what has
/// not been passed on yet, and takes out the notches that make: a notch is
/// [`POINTS_PER_NOTCH`] points. Up is positive, as a wheel's.
fn whole_notches(pending: &mut f32, pixels: f32, scale: f64) -> f32 {
    *pending += pixels / (POINTS_PER_NOTCH * scale) as f32;
    let notches = pending.trunc();
    *pending -= notches;
    notches
}

macro_rules! key_table {
    ($($name:ident),+ $(,)?) => {
        /// The game's key for a key of the keyboard (winit names them as the game does), if it has one.
        fn key_of(code: KeyCode) -> Option<Key> {
            match code {
                $(KeyCode::$name => Some(Key::$name),)+
                _ => None,
            }
        }

        /// Every key code the table above answers for.
        #[cfg(test)]
        const KEY_CODES: &[KeyCode] = &[$(KeyCode::$name),+];
    };
}

key_table! {
    KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM,
    KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
    ArrowUp, ArrowDown, ArrowLeft, ArrowRight,
    Space, Enter, Escape, Tab, Backspace, CapsLock,
    ShiftLeft, ShiftRight, ControlLeft, ControlRight, AltLeft, AltRight,
    Insert, Delete, Home, End, PageUp, PageDown,
    Minus, Equal, BracketLeft, BracketRight, Backslash,
    Semicolon, Quote, Comma, Period, Slash, Backquote,
    Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
    NumpadAdd, NumpadSubtract, NumpadMultiply, NumpadDivide, NumpadDecimal, NumpadEnter,
}

/// Fullscreen's display mode. The monitor is switched to the mode the settings choose (the one
/// with their size in pixels and their refresh rate, see [`sb4_look::monitors::choose`]) for this
/// program only, so the system puts the desktop's mode back if the program ends, however it ends
/// (a crash included). The game's mode is set while the game is in front and the desktop's is
/// back while it is not (as the player leaves with Cmd+Tab and returns), when the player leaves
/// fullscreen with the keyboard, when the monitor or the mode is changed in the settings menu,
/// and at the end (see [`leave`]). The window covers the monitor as in native fullscreen, as
/// borderless does: the system keeps the menu bar, the Dock and Cmd+Tab in order, and sizes the
/// window to the monitor again whenever its mode changes.
mod fullscreen {
    use super::*;
    use sb4_look::monitors::{self, ModeHandle};

    /// A monitor the game has switched. `M` is a mode of the monitor (a [`ModeHandle`]).
    #[cfg_attr(test, derive(Debug))]
    struct Held<M> {
        /// The monitor's display id.
        display: u32,
        /// The mode the monitor had before the game switched it.
        desktop: M,
        /// The mode the settings choose.
        game: M,
        /// The monitor is in the game's mode now.
        switched: bool,
        /// The game's mode is wanted while the game is in front. Not so while the player has left
        /// fullscreen.
        wanted: bool,
    }

    impl<M: Clone> Held<M> {
        /// Takes the monitor, which is in `now`, into `game` (see [`switch`]). `before` is what the
        /// game held already, and `there` says `now` and `game` show the same picture. `apply`
        /// sets a mode and says whether the monitor took it. `Ok` is what the game holds after;
        /// `Err` is `before` given back, where the monitor refused the mode.
        fn enter(
            before: Option<Held<M>>,
            display: u32,
            now: M,
            game: M,
            there: bool,
            in_front: bool,
            apply: &mut impl FnMut(u32, &M) -> bool,
        ) -> Result<Option<Held<M>>, Option<Held<M>>> {
            // The mode the monitor had before the game: kept while the game keeps the monitor.
            let desktop = match &before {
                Some(h) => h.desktop.clone(),
                None if there => return Ok(None),
                None => now,
            };
            if in_front && !there && !apply(display, &game) {
                return Err(before);
            }
            if !in_front && before.as_ref().is_some_and(|h| h.switched) {
                apply(display, &desktop);
            }
            Ok(Some(Held { display, desktop, game, switched: in_front, wanted: true }))
        }

        /// Sets the monitor's mode to the game's (`game`) or the desktop's, if it is not in it.
        fn set(&mut self, game: bool, apply: &mut impl FnMut(u32, &M) -> bool) {
            if self.switched == game {
                return;
            }
            let mode = if game { &self.game } else { &self.desktop };
            if apply(self.display, mode) {
                self.switched = game;
            }
        }

        /// The game is in front (`active`) or not: the desktop's mode goes back while it is not,
        /// and the game's mode comes back when it is, unless the player left fullscreen meanwhile.
        fn activate(&mut self, active: bool, apply: &mut impl FnMut(u32, &M) -> bool) {
            self.set(active && self.wanted, apply);
        }

        /// The player leaves fullscreen (`wanted` false), which gives the desktop's mode back, or
        /// returns to it, which sets the game's mode again.
        fn want(&mut self, wanted: bool, apply: &mut impl FnMut(u32, &M) -> bool) {
            self.wanted = wanted;
            self.set(wanted, apply);
        }

        /// Gives the monitor its desktop mode back if the game switched it.
        fn leave(self, apply: &mut impl FnMut(u32, &M) -> bool) {
            if self.switched {
                apply(self.display, &self.desktop);
            }
        }
    }

    /// The monitor switched, if any. Not kept in the window: the program's end gives the mode
    /// back from wherever it comes (see [`super::leave_fullscreen`]).
    static HELD: Mutex<Option<Held<ModeHandle>>> = Mutex::new(None);

    fn held() -> std::sync::MutexGuard<'static, Option<Held<ModeHandle>>> {
        HELD.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sets a mode on a monitor.
    fn apply(display: u32, mode: &ModeHandle) -> bool {
        monitors::switch_mode(display, mode)
    }

    /// Whether a monitor is in a mode of the game's own (or waits for the game to come to the
    /// front to be).
    pub(super) fn is_held() -> bool {
        held().is_some()
    }

    /// Whether the game has a monitor and wants its own mode on it: not so once the player has
    /// left fullscreen.
    pub(super) fn is_wanted() -> bool {
        held().as_ref().is_some_and(|h| h.wanted)
    }

    /// Switches `monitor` to the settings' mode, first giving the desktop's mode back on a monitor
    /// the game left. A monitor in the mode already is left as it is: a switch would black the
    /// screen out for nothing. That holds where the desktop's mode is a scaled one and the mode
    /// chosen is the same picture without scaling: the window then keeps the desktop mode's scale
    /// factor, and only a switch that happens anyway takes the unscaled mode. With `in_front`
    /// false the mode waits for the game's return. Where the monitor lists no such mode, or will
    /// not take it, nothing changes (the monitor the game had stays in its mode) and a line says
    /// so; the caller covers the monitor as borderless does.
    pub(super) fn switch(monitor: &MonitorHandle, display: &DisplaySettings, in_front: bool) {
        let id = monitor.native_id();
        let name = monitor.name().unwrap_or_else(|| id.to_string());
        if held().as_ref().is_some_and(|h| h.display != id) {
            leave();
        }
        let Some(game) = monitors::find_mode(id, display.width, display.height, display.refresh_rate) else {
            let rate = if display.refresh_rate == 0 { String::new() } else { format!(" at {} Hz", display.refresh_rate) };
            eprintln!("[window] {name} lists no {}x{} mode{rate}: using borderless", display.width, display.height);
            return;
        };
        let Some(now) = monitors::desktop_mode(id) else { return };
        let mut held = held();
        let there = now.listed.same_picture(&game.listed);
        let (width, height, rate) = (game.listed.width, game.listed.height, game.listed.rate());
        match Held::enter(held.take(), id, now, game, there, in_front, &mut apply) {
            Ok(entered) => {
                *held = entered;
                if in_front && !there {
                    eprintln!("[window] {name} switched to {width}x{height} at {rate} Hz");
                }
            }
            Err(before) => {
                eprintln!("[window] {name} would not switch to {}x{}: using borderless", display.width, display.height);
                *held = before;
            }
        }
    }

    /// The game is in front (`active`) or not (see [`Held::activate`]).
    pub(super) fn activate(active: bool) {
        if let Some(h) = held().as_mut() {
            h.activate(active, &mut apply);
        }
    }

    /// The player leaves fullscreen or returns to it (see [`Held::want`]). Called with the game
    /// in front.
    pub(super) fn want(wanted: bool) {
        if let Some(h) = held().as_mut() {
            h.want(wanted, &mut apply);
        }
    }

    /// Gives the monitor its desktop mode back if the game switched it, and forgets it.
    pub(super) fn leave() {
        if let Some(h) = held().take() {
            h.leave(&mut apply);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The modes the monitor was set to, in order, and whether it takes the next one.
        struct Monitor {
            set: Vec<(u32, &'static str)>,
            takes: bool,
        }

        impl Monitor {
            fn new() -> Monitor {
                Monitor { set: Vec::new(), takes: true }
            }

            fn apply(&mut self) -> impl FnMut(u32, &&'static str) -> bool + '_ {
                |display, mode| {
                    if self.takes {
                        self.set.push((display, *mode));
                    }
                    self.takes
                }
            }
        }

        fn entered(m: &mut Monitor, before: Option<Held<&'static str>>, there: bool, in_front: bool) -> Result<Option<Held<&'static str>>, Option<Held<&'static str>>> {
            Held::enter(before, 1, "desktop", "game", there, in_front, &mut m.apply())
        }

        #[test]
        fn a_game_in_front_switches_the_monitor() {
            let mut m = Monitor::new();
            let h = entered(&mut m, None, false, true).unwrap().unwrap();
            assert_eq!(m.set, [(1, "game")]);
            assert!(h.switched && h.wanted);
            assert_eq!((h.desktop, h.game), ("desktop", "game"));
        }

        #[test]
        fn a_monitor_in_the_mode_already_is_left_alone() {
            let mut m = Monitor::new();
            assert!(entered(&mut m, None, true, true).unwrap().is_none());
            assert!(m.set.is_empty());
        }

        #[test]
        fn a_game_in_the_background_waits_for_its_turn() {
            let mut m = Monitor::new();
            let mut h = entered(&mut m, None, false, false).unwrap().unwrap();
            assert!(m.set.is_empty() && !h.switched);
            h.activate(true, &mut m.apply());
            assert_eq!(m.set, [(1, "game")]);
            assert!(h.switched);
        }

        #[test]
        fn leaving_the_front_and_returning_swaps_the_modes() {
            let mut m = Monitor::new();
            let mut h = entered(&mut m, None, false, true).unwrap().unwrap();
            h.activate(false, &mut m.apply());
            h.activate(false, &mut m.apply());
            h.activate(true, &mut m.apply());
            assert_eq!(m.set, [(1, "game"), (1, "desktop"), (1, "game")]);
            assert!(h.switched);
        }

        #[test]
        fn a_refused_mode_keeps_what_the_game_held() {
            let mut m = Monitor::new();
            let before = entered(&mut m, None, false, true).unwrap();
            m.takes = false;
            let kept = entered(&mut m, before, false, true).unwrap_err().unwrap();
            assert!(kept.switched && kept.wanted);
            assert_eq!(m.set, [(1, "game")]);
            let mut m = Monitor::new();
            m.takes = false;
            assert!(entered(&mut m, None, false, true).unwrap_err().is_none());
        }

        #[test]
        fn a_new_mode_on_a_held_monitor_keeps_the_first_desktop_mode() {
            let mut m = Monitor::new();
            let before = entered(&mut m, None, false, true).unwrap();
            // The menu chooses another mode: the monitor is not in the desktop's mode now.
            let h = Held::enter(before, 1, "game", "other", false, true, &mut m.apply()).unwrap().unwrap();
            assert_eq!((h.desktop, h.game), ("desktop", "other"));
            assert_eq!(m.set, [(1, "game"), (1, "other")]);
        }

        #[test]
        fn a_mode_change_in_the_background_gives_the_desktop_mode_back() {
            let mut m = Monitor::new();
            let before = entered(&mut m, None, false, true).unwrap();
            let h = Held::enter(before, 1, "game", "other", false, false, &mut m.apply()).unwrap().unwrap();
            assert!(!h.switched);
            assert_eq!(m.set, [(1, "game"), (1, "desktop")]);
        }

        #[test]
        fn leaving_fullscreen_and_returning_to_it_works_twice() {
            let mut m = Monitor::new();
            let mut h = entered(&mut m, None, false, true).unwrap().unwrap();
            h.want(false, &mut m.apply());
            assert!(!h.wanted && !h.switched);
            // Losing and regaining the focus does not bring the game's mode back meanwhile.
            h.activate(false, &mut m.apply());
            h.activate(true, &mut m.apply());
            assert!(!h.switched);
            h.want(true, &mut m.apply());
            assert!(h.wanted && h.switched);
            assert_eq!(m.set, [(1, "game"), (1, "desktop"), (1, "game")]);
        }

        #[test]
        fn leaving_gives_the_desktop_mode_back_only_if_the_game_has_the_monitor() {
            let mut m = Monitor::new();
            let h = entered(&mut m, None, false, true).unwrap().unwrap();
            h.leave(&mut m.apply());
            assert_eq!(m.set, [(1, "game"), (1, "desktop")]);
            let mut m = Monitor::new();
            let h = entered(&mut m, None, false, false).unwrap().unwrap();
            h.leave(&mut m.apply());
            assert!(m.set.is_empty());
        }
    }
}

/// Keeping the screen on: an assertion with the power manager, held while the window has the focus.
mod power {
    use super::*;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(kind: *const c_void, level: u32, name: *const c_void, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: *const c_void, text: *const std::ffi::c_char, encoding: u32) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }

    /// The assertion held now (none is 0). Not kept in the window: the program's end lets it go
    /// from wherever it comes (see [`super::leave_fullscreen`]).
    static HELD: AtomicU32 = AtomicU32::new(0);

    const UTF8: u32 = 0x0800_0100;
    const LEVEL_ON: u32 = 255;

    /// Holds the screen on (and the Mac awake with it) while `playing`, or lets it go.
    pub(super) fn keep_awake(playing: bool) {
        if !playing {
            let held = HELD.swap(0, Ordering::Relaxed);
            if held != 0 {
                // SAFETY: `held` was given by the call below and is let go once.
                unsafe { IOPMAssertionRelease(held) };
            }
            return;
        }
        if HELD.load(Ordering::Relaxed) != 0 {
            return;
        }
        let mut id = 0;
        // SAFETY: both strings are made here and let go after the call, which copies them.
        unsafe {
            let kind = CFStringCreateWithCString(std::ptr::null(), c"PreventUserIdleDisplaySleep".as_ptr(), UTF8);
            let name = CFStringCreateWithCString(std::ptr::null(), c"FaceShip is being played".as_ptr(), UTF8);
            if IOPMAssertionCreateWithName(kind, LEVEL_ON, name, &mut id) == 0 {
                HELD.store(id, Ordering::Relaxed);
            }
            CFRelease(kind);
            CFRelease(name);
        }
    }
}

/// What the system's run loop is doing.
mod runloop {
    use super::*;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopDefaultMode: *const c_void;
        fn CFRunLoopGetCurrent() -> *const c_void;
        fn CFRunLoopCopyCurrentMode(run_loop: *const c_void) -> *const c_void;
        fn CFEqual(a: *const c_void, b: *const c_void) -> u8;
        fn CFRelease(object: *const c_void);
    }

    /// The loop is in a mode of its own, as it is while the player moves or sizes the window or
    /// has a menu open: the system runs it from inside the call that pumps the events.
    pub(super) fn in_modal_mode() -> bool {
        // SAFETY: the current loop's mode is copied (and let go) on the thread that runs it.
        unsafe {
            let mode = CFRunLoopCopyCurrentMode(CFRunLoopGetCurrent());
            if mode.is_null() {
                return false;
            }
            let modal = CFEqual(mode, kCFRunLoopDefaultMode) == 0;
            CFRelease(mode);
            modal
        }
    }
}

/// Quitting from the system: Cmd+Q, the Dock's menu, logging out, restarting. AppKit would end
/// the program at once; this ends it the game's way instead, there and then, so that a save in
/// progress is finished (see [`shutdown`]) and a logout or restart waiting on it goes on.
fn catch_quit(mtm: MainThreadMarker) {
    /// `applicationShouldTerminate:`: 1 is "quit now". The game's own end never comes back.
    extern "C" fn should_terminate(_this: &AnyObject, _command: Sel, _app: &AnyObject) -> usize {
        if window_thread().is_none() {
            return 1;
        }
        shutdown(0)
    }
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: winit's delegate answers no such message; one is added to its class, on the main
    // thread, before the application is asked about it again.
    unsafe {
        let Some(delegate) = app.delegate() else { return };
        let class: &AnyClass = (*Retained::as_ptr(&delegate).cast::<AnyObject>()).class();
        let imp: unsafe extern "C" fn() = std::mem::transmute(should_terminate as extern "C" fn(&AnyObject, Sel, &AnyObject) -> usize);
        objc2::ffi::class_addMethod(class as *const AnyClass as *mut _, sel!(applicationShouldTerminate:).as_ptr(), Some(imp), c"Q@:@".as_ptr());
        // (The application remembers what its delegate answers when it is set.)
        app.setDelegate(Some(&delegate));
    }
}

pub struct Display {
    /// Dropped before the event loop: the window, then what pumps it.
    handler: Handler,
    event_loop: EventLoop<Wake>,
    aspect: f64,
    refresh_rate: Option<u32>,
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

    /// Handles what the system has for the window, for up to `timeout` (for as long as it takes
    /// to be woken, with none). Ends the program where the system is quitting.
    fn pump(&mut self, timeout: Option<Duration>) {
        pump(&mut self.event_loop, &mut self.handler, timeout);
    }

    /// Runs the window until it is closed, then exits the process. The system's own loop runs all
    /// the while, and the frames are drawn from inside it (see [`Handler::about_to_wait`]).
    ///
    /// It is not left and entered again for each frame, as `pump` does: on macOS 27.3 with a 50 Hz
    /// main screen, a `pump` that waits for nothing took 19.7 ms (the median), about one refresh, and
    /// with up to three to a frame the title screen ran at 37 frames a second.
    pub fn run(mut self) -> ! {
        let shell = self.handler.shell.clone().expect("the window exists once it is created");
        self.handler.desktop = Some((Instant::now(), shell.desktop()));
        if let Err(e) = self.event_loop.run_app_on_demand(&mut self.handler) {
            eprintln!("error: the window's event loop: {e}");
            shutdown(1);
        }
        shutdown(0)
    }
}

/// Handles the system's events for `handler` for up to `timeout`; the system's quitting ends the
/// program.
fn pump(event_loop: &mut EventLoop<Wake>, handler: &mut Handler, timeout: Option<Duration>) {
    if let PumpStatus::Exit(code) = event_loop.pump_app_events(timeout, handler) {
        shutdown(code);
    }
    MODAL.with(|m| m.set(false));
}

/// Opens the window, starts Vulkan on it, and returns it with the sink the game's frames go into.
/// Call on the process's main thread, which is also the one that runs [`Display::run`].
pub fn create(options: Options) -> Result<(Display, FrameSink), String> {
    let mtm = MainThreadMarker::new().ok_or("the window can only be made on the main thread")?;
    let mut builder = EventLoop::<Wake>::with_user_event();
    builder.with_activate_ignoring_other_apps(!options.background);
    let event_loop = builder.build().map_err(|e| format!("start the event loop: {e}"))?;
    catch_quit(mtm);
    let plan = Plan { title: options.title.clone(), display: options.display.clone(), background: options.background, proxy: event_loop.create_proxy() };
    let mut display = Display { handler: Handler::new(plan), event_loop, aspect: 0.0, refresh_rate: None };
    // The first call runs the application up to its launch, which has the window made.
    let began = Instant::now();
    while display.handler.shell.is_none() {
        if let Some(e) = display.handler.failed.take() {
            return Err(e);
        }
        if began.elapsed() > OPENS_WITHIN {
            return Err("the window did not open".into());
        }
        display.pump(Some(Duration::ZERO));
    }
    let shell = display.handler.shell.clone().expect("the window was just made");
    if options.display.window_mode != WindowMode::Windowed {
        settle_in_fullscreen(&mut display, &shell);
    }
    // Gets the focus only when it is asked for; the player may be at work in another program.
    let waited = Instant::now();
    while !options.background && !shell.window.has_focus() && waited.elapsed() < FOCUSED_WITHIN {
        display.pump(Some(Duration::from_millis(10)));
    }
    let focused = shell.window.has_focus();
    fullscreen::activate(focused);
    sb4_input::focus(focused);
    shell.keep_awake(focused);
    FOCUSED.with(|f| f.set(focused));
    shell.fit_layer();
    shell.drawn_at.set(shell.client_size());
    shell.size_changed.set(false);
    let refresh_rate = shell.window.current_monitor().and_then(|m| refresh_rate(&m));
    let framed = options.display.window_mode == WindowMode::Windowed;
    let device = shell.device();
    let made = finish_create(&options, Platform { shell: shell.clone() }, framed, fullscreen::is_held(), refresh_rate, &device).inspect_err(|_| fullscreen::leave())?;
    display.aspect = made.aspect;
    display.refresh_rate = refresh_rate;
    Ok((display, made.sink))
}

/// Pumps until the window that was asked to go fullscreen has taken its monitor's size, which the
/// system does with a slide into a space of its own, or until that takes too long.
fn settle_in_fullscreen(display: &mut Display, shell: &Shell) {
    let began = Instant::now();
    let mut last = shell.client_size();
    let mut steady = 0;
    while began.elapsed() < FULLSCREEN_WITHIN && steady < 5 {
        display.pump(Some(Duration::from_millis(50)));
        let now = shell.client_size();
        steady = if now == last { steady + 1 } else { 0 };
        last = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_the_game_has_comes_from_a_key_of_the_keyboard() {
        for key in Key::ALL {
            assert!(KEY_CODES.iter().any(|&code| key_of(code) == Some(*key)), "no key code gives {key:?}");
        }
    }

    #[test]
    fn no_key_code_is_in_the_table_twice() {
        for (i, code) in KEY_CODES.iter().enumerate() {
            assert!(!KEY_CODES[..i].contains(code), "{code:?} is in the key table twice");
        }
    }

    #[test]
    fn the_keys_of_a_mac_keyboard_without_a_game_key_are_left_out() {
        assert_eq!(key_of(KeyCode::SuperLeft), None);
        assert_eq!(key_of(KeyCode::SuperRight), None);
        assert_eq!(key_of(KeyCode::Fn), None);
    }

    #[test]
    fn a_trackpad_scrolls_a_notch_for_forty_points() {
        let mut pending = 0.0;
        // On a screen of two pixels to the point, 80 pixels are 40 points.
        assert_eq!(whole_notches(&mut pending, 30.0, 2.0), 0.0);
        assert_eq!(whole_notches(&mut pending, 60.0, 2.0), 1.0);
        assert!((pending - 0.125).abs() < 1e-6);
        assert_eq!(whole_notches(&mut pending, -400.0, 2.0), -4.0);
    }

    #[test]
    fn a_framed_window_goes_in_the_middle_of_what_is_visible() {
        // A 1440x900-point screen with a menu bar of 25 points: the window is 1280x720 pixels at 2x.
        let (at, inner) = framed_rect((0.0, 25.0, 1440.0, 875.0), 28.0, 2.0, (1280, 720));
        assert_eq!(inner, (640.0, 360.0));
        assert_eq!(at, (400.0, 25.0 + (875.0 - 360.0 - 28.0) / 2.0));
    }

    #[test]
    fn a_framed_window_is_kept_to_the_visible_area() {
        let (at, inner) = framed_rect((100.0, 25.0, 1440.0, 875.0), 28.0, 1.0, (4000, 3000));
        assert_eq!(inner, (1440.0, 875.0 - 28.0));
        assert_eq!(at, (100.0, 25.0));
    }
}
