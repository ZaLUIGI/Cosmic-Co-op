//! The launcher's window through SDL 3, as the game's is on Linux and on Android: what eframe
//! does for it on a PC. On Android it has to be: the app's activity is SDL's, which brings the
//! gamepads, the fingers, the keyboard on the screen and the sound with it, none of which the
//! window library under eframe reads there. The launcher itself is the same.
//!
//! On Windows it is there in a development build only (the feature `sdl-window`), to run and
//! test on a PC what Android runs: with `--size 915x412` it has a phone's shape.
//!
//! Android takes the window's surface away whenever the app leaves the screen, and holds this
//! thread, inside SDL, until it is back: what is not saved by then may never be, so the app is
//! told first (see [`Window::leave`]), and has a new surface when it returns.

use crate::app::{LauncherApp, Opened};
use crate::egui_wgpu::{RenderState, ScreenDescriptor, wgpu};
use egui::{ViewportCommand, ViewportId, pos2, vec2};
use sb4_sdl::Rect as SdlRect;
use sb4_sdl::event::{self, Event};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// SDL's `SDL_Window`, only ever held by pointer.
type SdlWindow = *mut c_void;

/// `SDL_WindowFlags` used.
const FULLSCREEN: u64 = 0x1;
const HIGH_PIXEL_DENSITY: u64 = 0x2000;
const INPUT_FOCUS: u64 = 0x200;
const VULKAN: u64 = 0x1000_0000;

/// `SDL_SCANCODE_AC_BACK`: Android's Back, a key or a swipe from the screen's edge.
const BACK: u32 = 282;

/// The longest wait for an event with nothing to draw.
const IDLE: Duration = Duration::from_millis(500);

/// The functions of SDL the window calls, as its headers declare them.
struct Api {
    create_window: unsafe extern "C" fn(*const c_char, c_int, c_int, u64) -> SdlWindow,
    destroy_window: unsafe extern "C" fn(SdlWindow),
    minimize_window: unsafe extern "C" fn(SdlWindow) -> bool,
    get_window_flags: unsafe extern "C" fn(SdlWindow) -> u64,
    get_window_size: unsafe extern "C" fn(SdlWindow, *mut c_int, *mut c_int) -> bool,
    get_window_size_in_pixels: unsafe extern "C" fn(SdlWindow, *mut c_int, *mut c_int) -> bool,
    get_window_display_scale: unsafe extern "C" fn(SdlWindow) -> f32,
    get_window_safe_area: unsafe extern "C" fn(SdlWindow, *mut SdlRect) -> bool,
    get_window_properties: unsafe extern "C" fn(SdlWindow) -> u32,
    get_pointer_property: unsafe extern "C" fn(u32, *const c_char, *mut c_void) -> *mut c_void,
    #[cfg(target_os = "linux")]
    get_number_property: unsafe extern "C" fn(u32, *const c_char, i64) -> i64,
    wait_event_timeout: unsafe extern "C" fn(*mut Event, i32) -> bool,
    poll_event: unsafe extern "C" fn(*mut Event) -> bool,
    push_event: unsafe extern "C" fn(*mut Event) -> bool,
    register_events: unsafe extern "C" fn(c_int) -> u32,
    start_text_input: unsafe extern "C" fn(SdlWindow) -> bool,
    stop_text_input: unsafe extern "C" fn(SdlWindow) -> bool,
    text_input_active: unsafe extern "C" fn(SdlWindow) -> bool,
    set_clipboard_text: unsafe extern "C" fn(*const c_char) -> bool,
    open_url: unsafe extern "C" fn(*const c_char) -> bool,
    show_cursor: unsafe extern "C" fn() -> bool,
    hide_cursor: unsafe extern "C" fn() -> bool,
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
            destroy_window: function!("SDL_DestroyWindow"),
            minimize_window: function!("SDL_MinimizeWindow"),
            get_window_flags: function!("SDL_GetWindowFlags"),
            get_window_size: function!("SDL_GetWindowSize"),
            get_window_size_in_pixels: function!("SDL_GetWindowSizeInPixels"),
            get_window_display_scale: function!("SDL_GetWindowDisplayScale"),
            get_window_safe_area: function!("SDL_GetWindowSafeArea"),
            get_window_properties: function!("SDL_GetWindowProperties"),
            get_pointer_property: function!("SDL_GetPointerProperty"),
            #[cfg(target_os = "linux")]
            get_number_property: function!("SDL_GetNumberProperty"),
            wait_event_timeout: function!("SDL_WaitEventTimeout"),
            poll_event: function!("SDL_PollEvent"),
            push_event: function!("SDL_PushEvent"),
            register_events: function!("SDL_RegisterEvents"),
            start_text_input: function!("SDL_StartTextInput"),
            stop_text_input: function!("SDL_StopTextInput"),
            text_input_active: function!("SDL_TextInputActive"),
            set_clipboard_text: function!("SDL_SetClipboardText"),
            open_url: function!("SDL_OpenURL"),
            show_cursor: function!("SDL_ShowCursor"),
            hide_cursor: function!("SDL_HideCursor"),
        })
    }
}

/// Fingers as egui reads them: each as a touch, and the first one down as the pointer too, which
/// leaves the window as it is lifted (nothing is hovered with no finger there).
#[derive(Default)]
struct Fingers {
    pointer: Option<(u64, u64)>,
}

impl Fingers {
    /// The events of a finger's event of `kind` at `at` (points).
    fn events(&mut self, kind: u32, finger: event::Finger, at: egui::Pos2, modifiers: egui::Modifiers, out: &mut Vec<egui::Event>) {
        let phase = match kind {
            event::FINGER_DOWN => egui::TouchPhase::Start,
            event::FINGER_MOTION => egui::TouchPhase::Move,
            event::FINGER_UP => egui::TouchPhase::End,
            _ => egui::TouchPhase::Cancel,
        };
        out.push(egui::Event::Touch { device_id: egui::TouchDeviceId(finger.device), id: egui::TouchId(finger.id), phase, pos: at, force: None });
        let this = (finger.device, finger.id);
        if self.pointer.is_some_and(|pointer| pointer != this) {
            return;
        }
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers };
        match phase {
            egui::TouchPhase::Start => {
                self.pointer = Some(this);
                out.extend([egui::Event::PointerMoved(at), button(true)]);
            }
            // (One that was down before the window was there was never the pointer.)
            _ if self.pointer.is_none() => {}
            egui::TouchPhase::Move => out.push(egui::Event::PointerMoved(at)),
            egui::TouchPhase::End => {
                self.pointer = None;
                out.extend([button(false), egui::Event::PointerGone]);
            }
            egui::TouchPhase::Cancel => self.let_go(modifiers, out),
        }
    }

    /// The finger that is the pointer is taken away without being lifted (the system took it for
    /// a swipe of its own, or the app left the screen). Lifted far outside the window, it presses
    /// nothing: egui would hold the button down for good if it only went.
    fn let_go(&mut self, modifiers: egui::Modifiers, out: &mut Vec<egui::Event>) {
        if self.pointer.take().is_some() {
            let pos = pos2(-10_000.0, -10_000.0);
            out.extend([
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers },
                egui::Event::PointerGone,
            ]);
        }
    }
}

/// The modifier keys of `SDL_Keymod`: either of each.
fn modifiers(held: u16) -> egui::Modifiers {
    let ctrl = held & 0x00C0 != 0;
    egui::Modifiers { alt: held & 0x0300 != 0, ctrl, shift: held & 0x0003 != 0, mac_cmd: false, command: ctrl }
}

/// How long to wait for an event, in SDL's whole milliseconds: never past the time the next
/// frame is due.
fn wait_ms(left: Duration) -> i32 {
    left.min(IDLE).as_millis() as i32
}

/// What draws the frames: wgpu on Vulkan, as eframe sets it up, on a surface that comes and goes.
struct Painter {
    instance: wgpu::Instance,
    render: RenderState,
    surface: Option<Surface>,
    /// That there is none to be had was said.
    none_said: bool,
}

struct Surface {
    surface: wgpu::Surface<'static>,
    /// The size it was last set up for (none yet).
    size: (u32, u32),
    /// Its pictures can be copied from (for a screenshot).
    copies: bool,
}

impl Painter {
    fn new(window: SdlWindow, api: &Api) -> Result<Painter, String> {
        let config = crate::app::renderer_config();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: config.supported_backends, ..Default::default() });
        let surface = make_surface(&instance, window, api)?;
        let render = pollster::block_on(RenderState::create(&config, &instance, &surface, None, 1, true)).map_err(|e| {
            format!("The launcher draws with Vulkan, and no Vulkan graphics driver could be used ({e}).")
        })?;
        let mut painter = Painter { instance, render, surface: None, none_said: false };
        painter.take(surface);
        Ok(painter)
    }

    fn take(&mut self, surface: wgpu::Surface<'static>) {
        let copies = surface.get_capabilities(&self.render.adapter).usages.contains(wgpu::TextureUsages::COPY_SRC);
        self.surface = Some(Surface { surface, size: (0, 0), copies });
        self.none_said = false;
    }

    /// Has a surface on `window` again, after it was taken away. False while there is none.
    fn resume(&mut self, window: SdlWindow, api: &Api) -> bool {
        if self.surface.is_none() {
            match make_surface(&self.instance, window, api) {
                Ok(surface) => self.take(surface),
                // (Asked for at each frame: said once.)
                Err(e) if !self.none_said => {
                    eprintln!("[window] {e}");
                    self.none_said = true;
                }
                Err(_) => {}
            }
        }
        self.surface.is_some()
    }

    /// Lets go of the surface, whose window is about to be taken away. What was drawn on it is
    /// done first.
    fn suspend(&mut self) {
        if self.surface.is_some() {
            self.render.device.poll(wgpu::Maintain::Wait);
            self.surface = None;
        }
    }

    /// Sets the surface up for pictures of `size` where it is not yet. False when it cannot be
    /// (its window went meanwhile): it is let go of then.
    fn set_up(&mut self, size: (u32, u32)) -> bool {
        let render = &self.render;
        let Some(surface) = &mut self.surface else { return false };
        if surface.size == size {
            return true;
        }
        let config = crate::app::renderer_config();
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | if surface.copies { wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() };
        let Some(default) = surface.surface.get_default_config(&render.adapter, size.0, size.1) else {
            eprintln!("[window] the graphics card cannot draw on the window");
            self.surface = None;
            return false;
        };
        let wanted = wgpu::SurfaceConfiguration {
            usage,
            format: render.target_format,
            present_mode: config.present_mode,
            desired_maximum_frame_latency: config.desired_maximum_frame_latency.unwrap_or(2),
            view_formats: vec![render.target_format],
            ..default
        };
        // (wgpu ends the program where the window went between SDL's saying so and this.)
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| surface.surface.configure(&render.device, &wanted)));
        if done.is_err() {
            eprintln!("[window] the window's surface is gone");
            self.surface = None;
            return false;
        }
        surface.size = size;
        true
    }

    /// Takes in what egui changed of its pictures and draws the frame, `size` pixels large. With
    /// `shoot`, gives back a copy of it where the surface allows one.
    fn paint(&mut self, size: (u32, u32), pixels_per_point: f32, shapes: &[egui::ClippedPrimitive], textures: &egui::TexturesDelta, shoot: bool) -> Option<egui::ColorImage> {
        let shown = size.0 > 0 && size.1 > 0 && self.set_up(size);
        let Painter { render, surface, .. } = self;
        let mut renderer = render.renderer.write();
        for (id, change) in &textures.set {
            renderer.update_texture(&render.device, &render.queue, *id, change);
        }
        let mut shot = None;
        if let Some(surface) = surface.as_mut().filter(|_| shown) {
            match surface.surface.get_current_texture() {
                Ok(frame) => {
                    let mut encoder = render.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("launcher") });
                    let screen = ScreenDescriptor { size_in_pixels: [size.0, size.1], pixels_per_point };
                    let first = renderer.update_buffers(&render.device, &render.queue, &mut encoder, shapes, &screen);
                    let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
                    {
                        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("launcher"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &view,
                                resolve_target: None,
                                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: None,
                            occlusion_query_set: None,
                        });
                        // (The encoder is not touched again until the pass has ended.)
                        renderer.render(&mut pass.forget_lifetime(), shapes, &screen);
                    }
                    let copy = (shoot && surface.copies).then(|| copy_out(&render.device, &mut encoder, &frame.texture, size));
                    render.queue.submit(first.into_iter().chain([encoder.finish()]));
                    shot = copy.and_then(|copy| read_back(&render.device, &copy, render.target_format, size));
                    frame.present();
                }
                // Set up again for the next frame: its window was resized, or is another.
                Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => surface.size = (0, 0),
                Err(wgpu::SurfaceError::Timeout) => {}
                Err(e) => eprintln!("[window] a frame was left out: {e}"),
            }
        }
        for id in &textures.free {
            renderer.free_texture(id);
        }
        shot
    }
}

/// The bytes of a row in a buffer a picture `width` pixels wide is copied to.
fn row_bytes(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

fn copy_out(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, picture: &wgpu::Texture, (width, height): (u32, u32)) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("screenshot"),
        size: u64::from(row_bytes(width)) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        picture.as_image_copy(),
        wgpu::ImageCopyBuffer { buffer: &buffer, layout: wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(row_bytes(width)), rows_per_image: None } },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    buffer
}

fn read_back(device: &wgpu::Device, buffer: &wgpu::Buffer, format: wgpu::TextureFormat, (width, height): (u32, u32)) -> Option<egui::ColorImage> {
    let blue_first = matches!(format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
    let (tell, told) = std::sync::mpsc::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
        let _ = tell.send(result);
    });
    device.poll(wgpu::Maintain::Wait);
    told.recv().ok()?.ok()?;
    let bytes = buffer.slice(..).get_mapped_range();
    let pixels = bytes
        .chunks_exact(row_bytes(width) as usize)
        .flat_map(|row| row[..width as usize * 4].chunks_exact(4))
        .map(|p| if blue_first { egui::Color32::from_rgb(p[2], p[1], p[0]) } else { egui::Color32::from_rgb(p[0], p[1], p[2]) })
        .collect();
    Some(egui::ColorImage { size: [width as usize, height as usize], pixels })
}

/// A surface on what SDL's window is on this system.
fn make_surface(instance: &wgpu::Instance, window: SdlWindow, api: &Api) -> Result<wgpu::Surface<'static>, String> {
    use wgpu::rwh;
    let properties = unsafe { (api.get_window_properties)(window) };
    let pointer = |name: &CStr| unsafe { (api.get_pointer_property)(properties, name.as_ptr(), std::ptr::null_mut()) };
    let on: Option<(rwh::RawDisplayHandle, rwh::RawWindowHandle)>;
    // (Its view on a Mac takes AppKit to find, and no one needs this window there.)
    #[cfg(target_os = "macos")]
    {
        let _ = pointer;
        on = None;
    }
    #[cfg(target_os = "linux")]
    {
        use std::ptr::NonNull;
        let wayland = NonNull::new(pointer(c"SDL.window.wayland.display")).zip(NonNull::new(pointer(c"SDL.window.wayland.surface")));
        on = wayland
            .map(|(display, surface)| {
                (rwh::RawDisplayHandle::Wayland(rwh::WaylandDisplayHandle::new(display)), rwh::RawWindowHandle::Wayland(rwh::WaylandWindowHandle::new(surface)))
            })
            .or_else(|| {
                let display = NonNull::new(pointer(c"SDL.window.x11.display"))?;
                let window = unsafe { (api.get_number_property)(properties, c"SDL.window.x11.window".as_ptr(), 0) };
                (window != 0).then(|| {
                    let screen = 0;
                    (rwh::RawDisplayHandle::Xlib(rwh::XlibDisplayHandle::new(Some(display), screen)), rwh::RawWindowHandle::Xlib(rwh::XlibWindowHandle::new(window as _)))
                })
            });
    }
    #[cfg(target_os = "android")]
    {
        on = std::ptr::NonNull::new(pointer(c"SDL.window.android.window")).map(|native| {
            (rwh::RawDisplayHandle::Android(rwh::AndroidDisplayHandle::new()), rwh::RawWindowHandle::AndroidNdk(rwh::AndroidNdkWindowHandle::new(native)))
        });
    }
    #[cfg(windows)]
    {
        on = std::num::NonZeroIsize::new(pointer(c"SDL.window.win32.hwnd") as isize).map(|native| {
            let mut handle = rwh::Win32WindowHandle::new(native);
            handle.hinstance = std::num::NonZeroIsize::new(pointer(c"SDL.window.win32.instance") as isize);
            (rwh::RawDisplayHandle::Windows(rwh::WindowsDisplayHandle::new()), rwh::RawWindowHandle::Win32(handle))
        });
    }
    let Some((raw_display_handle, raw_window_handle)) = on else {
        return Err("the window has nothing to draw on yet".into());
    };
    // SAFETY: the window is SDL's and there; the surface is let go of before it goes (see
    // `Painter::suspend`).
    unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle { raw_display_handle, raw_window_handle }) }
        .map_err(|e| format!("the window cannot be drawn on: {e}"))
}

/// When egui, on whatever thread, asked for the next frame.
type Asked = Arc<Mutex<Option<Instant>>>;

struct Window {
    api: Api,
    window: SdlWindow,
    painter: Painter,
    ctx: egui::Context,
    began: Instant,
    asked: Asked,
    /// The window shows nothing: on Android the app is off the screen.
    unseen: bool,
    focused: bool,
    /// Its close was asked for, by the system.
    close: bool,
    fingers: Fingers,
    modifiers: egui::Modifiers,
    /// What happened since the last frame.
    events: Vec<egui::Event>,
    /// The keyboard on the screen was asked for.
    typing: bool,
    /// It came, and has not been put away since.
    keyboard: bool,
    cursor_hidden: bool,
    shoot: bool,
}

/// On Android a full-screen window, as the game's is: SDL lays any other out below the status bar,
/// whose place then stays black once the bar is hidden.
fn window_flags() -> u64 {
    let flags = VULKAN | HIGH_PIXEL_DENSITY;
    if cfg!(target_os = "android") { flags | FULLSCREEN } else { flags }
}

/// Opens the window, `size` points large where the system leaves that to it, and runs the
/// launcher that `make` makes in it until it closes.
pub fn run(title: &str, size: (f32, f32), make: impl FnOnce(Opened) -> Option<LauncherApp>) -> Result<(), String> {
    let version = sb4_sdl::version()?;
    let api = Api::load()?;
    // Before the window. A finger is read as a finger and not as a mouse too, and a mouse not as a
    // finger too; Back comes as a key, for the launcher to go back with.
    sb4_sdl::hint(c"SDL_TOUCH_MOUSE_EVENTS", c"0");
    sb4_sdl::hint(c"SDL_MOUSE_TOUCH_EVENTS", c"0");
    sb4_sdl::hint(c"SDL_ANDROID_TRAP_BACK_BUTTON", c"1");
    sb4_sdl::hint(c"SDL_ORIENTATIONS", c"LandscapeLeft LandscapeRight");
    sb4_sdl::init(sb4_sdl::INIT_VIDEO)?;
    // The screen may turn off as it likes. (SDL's video has started before this, for the list of
    // screens, and keeps the screen on from then: a hint would come too late.)
    sb4_sdl::let_screen_sleep(true);
    let title = CString::new(title).unwrap_or_default();
    let window = unsafe { (api.create_window)(title.as_ptr(), size.0 as c_int, size.1 as c_int, window_flags()) };
    if window.is_null() {
        return Err(format!("the window could not be made: {}", sb4_sdl::error()));
    }
    let wake = unsafe { (api.register_events)(1) };
    let painter = Painter::new(window, &api)?;
    eprintln!("[window] SDL {}, drawn by {}", sb4_sdl::words(version), painter.render.adapter.get_info().name);
    let ctx = egui::Context::default();
    let asked = Asked::default();
    on_ask(&ctx, asked.clone(), wake, api.push_event);
    let opened = Opened { ctx: ctx.clone(), cards: crate::app::cards_of(&painter.render.available_adapters), window: None };
    let Some(app) = make(opened) else {
        return Err("the game's look could not be uploaded to the graphics card".into());
    };
    let focused = unsafe { (api.get_window_flags)(window) } & INPUT_FOCUS != 0;
    let mut window = Window {
        api,
        window,
        painter,
        ctx,
        began: Instant::now(),
        asked,
        unseen: false,
        focused,
        close: false,
        fingers: Fingers::default(),
        modifiers: egui::Modifiers::default(),
        events: Vec::new(),
        typing: false,
        keyboard: false,
        cursor_hidden: false,
        shoot: false,
    };
    window.run(app);
    Ok(())
}

/// Notes when egui asks for a frame, and wakes the window where another thread asked (a job that
/// has ended, say): this one looks at the note before it waits.
fn on_ask(ctx: &egui::Context, asked: Asked, wake: u32, push: unsafe extern "C" fn(*mut Event) -> bool) {
    let own = std::thread::current().id();
    ctx.set_request_repaint_callback(move |info| {
        let at = Instant::now() + info.delay;
        {
            let mut asked = asked.lock().unwrap_or_else(|e| e.into_inner());
            *asked = Some(asked.map_or(at, |before| before.min(at)));
        }
        if std::thread::current().id() != own {
            let mut event = Event::new();
            event.0[0..4].copy_from_slice(&wake.to_ne_bytes());
            // SAFETY: SDL copies the event; any thread may push one.
            unsafe { push(&mut event) };
        }
    });
}

impl Window {
    fn run(&mut self, mut app: LauncherApp) {
        let mut next = Instant::now();
        loop {
            // The next frame: for input at once, else when it was asked for.
            if self.take_events(next, &mut app) {
                next = Instant::now();
            }
            if let Some(asked) = self.asked.lock().unwrap_or_else(|e| e.into_inner()).take() {
                next = next.min(asked);
            }
            // (Closed while it is off the screen, as when it is swiped away: no frame comes to ask
            // about it, and SDL waits for this thread to end.)
            if self.unseen && self.close {
                break;
            }
            if self.unseen || Instant::now() < next {
                if self.unseen {
                    next = Instant::now() + IDLE;
                }
                continue;
            }
            let (delay, quit) = self.frame(&mut app);
            if quit {
                break;
            }
            next = Instant::now() + delay;
        }
        app.close();
        // What is left goes in order: the launcher's pictures, the surface, the window under it.
        drop(app);
        self.painter.suspend();
        unsafe { (self.api.destroy_window)(self.window) };
        sb4_sdl::quit(sb4_sdl::INIT_VIDEO);
    }

    /// Waits for SDL's events, until `until` at most, and takes in all there are. Whether any of
    /// them is one to draw a frame for.
    fn take_events(&mut self, until: Instant, app: &mut LauncherApp) -> bool {
        let mut event = Event::new();
        let mut any = false;
        let left = until.saturating_duration_since(Instant::now());
        let api = &self.api;
        let mut there = if left.is_zero() {
            unsafe { (api.poll_event)(&mut event) }
        } else if cfg!(target_os = "android") {
            event::wait_in_steps(left.min(IDLE), Duration::from_millis(5), || unsafe { (api.poll_event)(&mut event) })
        } else {
            unsafe { (api.wait_event_timeout)(&mut event, wait_ms(left)) }
        };
        while there {
            any |= self.take_event(&event, app);
            there = unsafe { (self.api.poll_event)(&mut event) };
        }
        any
    }

    fn take_event(&mut self, event: &Event, app: &mut LauncherApp) -> bool {
        match event.kind() {
            event::QUIT | event::WINDOW_CLOSE_REQUESTED => self.close = true,
            event::WINDOW_MINIMIZED | event::WINDOW_HIDDEN => self.leave(app),
            event::WINDOW_RESTORED | event::WINDOW_SHOWN | event::WINDOW_EXPOSED => {
                if !self.painter.resume(self.window, &self.api) {
                    // A later one of these tells of the surface.
                    return false;
                }
                if std::mem::take(&mut self.unseen) {
                    app.back_on_screen();
                }
            }
            event::WINDOW_RESIZED | event::WINDOW_PIXEL_SIZE_CHANGED | event::WINDOW_DISPLAY_SCALE_CHANGED | event::WINDOW_SAFE_AREA_CHANGED => {}
            kind @ (event::WINDOW_FOCUS_GAINED | event::WINDOW_FOCUS_LOST) => {
                self.focused = kind == event::WINDOW_FOCUS_GAINED;
                self.events.push(egui::Event::WindowFocused(self.focused));
            }
            event::WINDOW_MOUSE_LEAVE => self.events.push(egui::Event::PointerGone),
            kind @ (event::KEY_DOWN | event::KEY_UP) => {
                // SDL_KeyboardEvent: scancode @24 (a USB usage), the modifiers @32, down @36,
                // repeat @37.
                self.modifiers = modifiers(event.u32(32) as u16);
                let key = match event.u32(24) {
                    BACK => Some(egui::Key::Escape),
                    code => sb4_input::scancode::usb(code).and_then(crate::capture::egui_key),
                };
                let Some(key) = key else { return false };
                self.events.push(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: kind == event::KEY_DOWN,
                    repeat: event.u8(37) != 0,
                    modifiers: self.modifiers,
                });
            }
            event::TEXT_INPUT => {
                let text = event.text();
                if text.is_empty() {
                    return false;
                }
                self.events.push(egui::Event::Text(text));
            }
            // Put away with its own button, text would still be taken (Back ends that: see `answer`).
            event::SCREEN_KEYBOARD_HIDDEN if self.typing => app.stop_typing(),
            // A pen is a finger as well as this mouse of its own (`which` @20 is `SDL_PEN_MOUSEID`).
            event::MOUSE_MOTION | event::MOUSE_BUTTON_DOWN | event::MOUSE_BUTTON_UP if event.u32(20) == event::PEN_MOUSE => {}
            event::MOUSE_MOTION => {
                // SDL_MouseMotionEvent: x @28, y @32, in the window's units.
                let at = self.point(event.f32(28), event.f32(32));
                self.events.push(egui::Event::PointerMoved(at));
            }
            kind @ (event::MOUSE_BUTTON_DOWN | event::MOUSE_BUTTON_UP) => {
                // SDL_MouseButtonEvent: button @24, x @28, y @32.
                let button = match event.u8(24) {
                    1 => egui::PointerButton::Primary,
                    2 => egui::PointerButton::Middle,
                    3 => egui::PointerButton::Secondary,
                    4 => egui::PointerButton::Extra1,
                    5 => egui::PointerButton::Extra2,
                    _ => return false,
                };
                let pos = self.point(event.f32(28), event.f32(32));
                let pressed = kind == event::MOUSE_BUTTON_DOWN;
                self.events.extend([egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button, pressed, modifiers: self.modifiers }]);
            }
            event::MOUSE_WHEEL => {
                // SDL_MouseWheelEvent: x @24, y @28, direction @32 (1: the desktop turns it round).
                let turn = if event.u32(32) == 1 { -1.0 } else { 1.0 };
                let delta = vec2(event.f32(24), event.f32(28)) * turn;
                self.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta, modifiers: self.modifiers });
            }
            kind @ event::FINGER_DOWN..=event::FINGER_CANCELED => {
                let finger = event.finger();
                let (size, scale) = (self.pixels(), self.pixels_per_point());
                let at = pos2(finger.at[0] * size.0 as f32 / scale, finger.at[1] * size.1 as f32 / scale);
                self.fingers.events(kind, finger, at, self.modifiers, &mut self.events);
            }
            // (Another thread's asking for a frame is noted beside it. The rest, a gamepad's stick
            // among it, says nothing the launcher reads here.)
            _ => return false,
        }
        true
    }

    /// The app leaves the screen: the surface goes, and what must outlive it is written, since
    /// Android may end the program before it is back (SDL holds this thread until then).
    fn leave(&mut self, app: &mut LauncherApp) {
        if std::mem::replace(&mut self.unseen, true) {
            return;
        }
        // (A finger that was down is never told of again.)
        self.fingers.let_go(self.modifiers, &mut self.events);
        self.painter.suspend();
        app.off_screen();
    }

    fn pixels(&self) -> (u32, u32) {
        let (mut w, mut h) = (0, 0);
        unsafe { (self.api.get_window_size_in_pixels)(self.window, &mut w, &mut h) };
        (w.max(0) as u32, h.max(0) as u32)
    }

    /// The window's size in its own units, which its mouse and its safe area are told in.
    fn units(&self) -> (f32, f32) {
        let (mut w, mut h) = (0, 0);
        unsafe { (self.api.get_window_size)(self.window, &mut w, &mut h) };
        (w.max(1) as f32, h.max(1) as f32)
    }

    fn pixels_per_point(&self) -> f32 {
        let scale = unsafe { (self.api.get_window_display_scale)(self.window) };
        crate::app::pixels_per_point(self.pixels(), if scale > 0.0 { scale } else { 1.0 })
    }

    /// A place in the window's units, in points.
    fn point(&self, x: f32, y: f32) -> egui::Pos2 {
        let (size, units, scale) = (self.pixels(), self.units(), self.pixels_per_point());
        pos2(x / units.0 * size.0 as f32 / scale, y / units.1 * size.1 as f32 / scale)
    }

    /// How far the screen's cutouts and rounded corners reach in from each side, in points: left,
    /// top, right, bottom.
    fn insets(&self) -> [f32; 4] {
        let (size, units, scale) = (self.pixels(), self.units(), self.pixels_per_point());
        let mut safe = SdlRect::default();
        if !unsafe { (self.api.get_window_safe_area)(self.window, &mut safe) } || safe.w <= 0 || safe.h <= 0 {
            return [0.0; 4];
        }
        let (x, y) = (size.0 as f32 / units.0 / scale, size.1 as f32 / units.1 / scale);
        let (right, bottom) = ((safe.x + safe.w) as f32, (safe.y + safe.h) as f32);
        [safe.x as f32 * x, safe.y as f32 * y, (units.0 - right) * x, (units.1 - bottom) * y].map(|inset| inset.max(0.0))
    }

    /// Draws a frame, does what the launcher asked of the window in it, and says when the next
    /// is wanted and whether the launcher is to end.
    fn frame(&mut self, app: &mut LauncherApp) -> (Duration, bool) {
        let ctx = self.ctx.clone();
        // (There is one, unless the window's went without a word: when the app leaves the screen and
        // is back before SDL is asked for events, it says neither.)
        self.painter.resume(self.window, &self.api);
        let (size, scale) = (self.pixels(), self.pixels_per_point());
        app.set_insets(self.insets());
        let mut input = self.input(size, scale);
        app.prepare_frame(&ctx, &mut input);
        let output = ctx.run(input, |ctx| app.draw(ctx));
        let shapes = ctx.tessellate(output.shapes, output.pixels_per_point);
        let shoot = std::mem::take(&mut self.shoot);
        if let Some(image) = self.painter.paint(size, output.pixels_per_point, &shapes, &output.textures_delta, shoot) {
            self.events.push(egui::Event::Screenshot { viewport_id: ViewportId::ROOT, image: Arc::new(image) });
        }
        if self.answer(output.platform_output, app.typing()) {
            app.stop_typing();
        }
        let mut quit = std::mem::take(&mut self.close);
        let mut delay = IDLE;
        if let Some(viewport) = output.viewport_output.get(&ViewportId::ROOT) {
            delay = delay.min(viewport.repaint_delay);
            for command in &viewport.commands {
                match command {
                    ViewportCommand::Close => quit = true,
                    ViewportCommand::CancelClose => quit = false,
                    ViewportCommand::Minimized(true) => {
                        unsafe { (self.api.minimize_window)(self.window) };
                    }
                    ViewportCommand::Screenshot => {
                        self.shoot = true;
                        delay = Duration::ZERO;
                    }
                    // (The rest is for a window on a desktop.)
                    _ => {}
                }
            }
        }
        (delay, quit)
    }

    fn input(&mut self, size: (u32, u32), scale: f32) -> egui::RawInput {
        let points = vec2(size.0 as f32 / scale, size.1 as f32 / scale);
        let whole = egui::Rect::from_min_size(egui::Pos2::ZERO, points);
        let info = egui::ViewportInfo {
            events: if self.close { vec![egui::ViewportEvent::Close] } else { Vec::new() },
            native_pixels_per_point: Some(scale),
            monitor_size: Some(points),
            inner_rect: Some(whole),
            outer_rect: Some(whole),
            minimized: Some(false),
            maximized: Some(false),
            fullscreen: Some(cfg!(target_os = "android")),
            focused: Some(self.focused),
            ..Default::default()
        };
        egui::RawInput {
            viewport_id: ViewportId::ROOT,
            viewports: std::iter::once((ViewportId::ROOT, info)).collect(),
            screen_rect: Some(whole),
            max_texture_side: Some(self.painter.render.device.limits().max_texture_dimension_2d as usize),
            time: Some(self.began.elapsed().as_secs_f64()),
            modifiers: self.modifiers,
            events: std::mem::take(&mut self.events),
            focused: self.focused,
            ..Default::default()
        }
    }

    /// What egui asks of the system after a frame, and the keyboard on the screen while the
    /// launcher takes text (`typing`). True when the player has put that keyboard away, with Back:
    /// no more text comes.
    fn answer(&mut self, output: egui::PlatformOutput, typing: bool) -> bool {
        let api = &self.api;
        if let Some(url) = output.open_url.and_then(|open| CString::new(open.url).ok())
            && !unsafe { (api.open_url)(url.as_ptr()) }
        {
            eprintln!("[window] the page could not be opened: {}", sb4_sdl::error());
        }
        if !output.copied_text.is_empty()
            && let Ok(text) = CString::new(output.copied_text)
        {
            unsafe { (api.set_clipboard_text)(text.as_ptr()) };
        }
        let hide = output.cursor_icon == egui::CursorIcon::None;
        if std::mem::replace(&mut self.cursor_hidden, hide) != hide {
            unsafe { if hide { (api.hide_cursor)() } else { (api.show_cursor)() } };
        }
        let active = || unsafe { (api.text_input_active)(self.window) };
        if std::mem::replace(&mut self.typing, typing) != typing {
            unsafe {
                if typing {
                    (api.start_text_input)(self.window);
                } else if active() {
                    (api.stop_text_input)(self.window);
                }
            }
            self.keyboard = typing && active();
            return false;
        }
        self.keyboard && !active() && std::mem::take(&mut self.keyboard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: egui::Modifiers = egui::Modifiers::NONE;

    fn finger(id: u64) -> event::Finger {
        event::Finger { device: 1, id, at: [0.0; 2] }
    }

    /// What the pointer does in `events`: `moved`, `down`, `up`, `gone`.
    fn pointer(events: &[egui::Event]) -> Vec<&'static str> {
        events
            .iter()
            .filter_map(|event| match event {
                egui::Event::PointerMoved(_) => Some("moved"),
                egui::Event::PointerButton { pressed, .. } => Some(if *pressed { "down" } else { "up" }),
                egui::Event::PointerGone => Some("gone"),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_first_finger_down_is_the_pointer_and_a_second_only_a_touch() {
        let mut fingers = Fingers::default();
        let mut tell = |kind, id| {
            let mut out = Vec::new();
            fingers.events(kind, finger(id), pos2(10.0, 20.0), NONE, &mut out);
            assert_eq!(out.iter().filter(|e| matches!(e, egui::Event::Touch { .. })).count(), 1);
            pointer(&out)
        };
        assert_eq!(tell(event::FINGER_DOWN, 5), ["moved", "down"]);
        assert_eq!(tell(event::FINGER_DOWN, 6), [""; 0]);
        assert_eq!(tell(event::FINGER_MOTION, 6), [""; 0]);
        assert_eq!(tell(event::FINGER_MOTION, 5), ["moved"]);
        assert_eq!(tell(event::FINGER_UP, 5), ["up", "gone"]);
        // The other one stays what it was: lifted, it lets go of nothing.
        assert_eq!(tell(event::FINGER_MOTION, 6), [""; 0]);
        assert_eq!(tell(event::FINGER_UP, 6), [""; 0]);
        // The next one down is the pointer again; the system may take it away (a swipe from the
        // edge), which is no click.
        assert_eq!(tell(event::FINGER_DOWN, 7), ["moved", "down"]);
        assert_eq!(tell(event::FINGER_CANCELED, 7), ["moved", "up", "gone"]);
        assert_eq!(tell(event::FINGER_DOWN, 8), ["moved", "down"]);
    }

    #[test]
    fn the_wait_for_events_never_runs_past_the_frame_that_is_due() {
        assert_eq!(wait_ms(Duration::from_micros(16_600)), 16);
        assert_eq!(wait_ms(Duration::from_micros(400)), 0);
        assert_eq!(wait_ms(Duration::from_secs(20)), IDLE.as_millis() as i32);
    }

    #[test]
    fn either_key_of_a_pair_is_the_modifier() {
        assert_eq!(modifiers(0), NONE);
        assert!(modifiers(0x0001).shift && modifiers(0x0002).shift);
        assert!(modifiers(0x0040).ctrl && modifiers(0x0080).command);
        assert!(modifiers(0x0100).alt && modifiers(0x0200).alt && !modifiers(0x0200).ctrl);
    }

    #[test]
    fn a_copied_pictures_rows_are_as_long_as_the_graphics_card_wants_them() {
        assert_eq!([row_bytes(64), row_bytes(65), row_bytes(1920)], [256, 512, 7680]);
    }
}
