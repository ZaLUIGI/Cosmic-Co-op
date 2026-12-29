//! The performance overlay: a frame-rate counter, or a developer panel, drawn over the finished
//! picture on the swapchain image of every frame that is shown (so at the window's own
//! resolution, between game frames too, and never inside the game's framebuffer copies). The VR
//! options are drawn the same way, there and on the headset's screen, with the launcher's own
//! look (see [`crate::painter`]).
//!
//! It is drawn with the game's own lettering and box pictures, read from the game's files the
//! first time it is switched on (see [`art`]); where they cannot be read it stays off and says
//! why in the log. While it is off nothing is measured and nothing is drawn.

pub(crate) mod art;
mod layout;

use crate::gpu::{Allocator, Gpu, HostBuffer, Image, Result, barrier};
use crate::coop_panel::CoopPanel;
use crate::name_tags::NameTags;
use crate::painter::{MenuFrame, Page, Painter};
use crate::power_up_bar::PowerUpBar;
use art::{ATLAS_LEVELS, ATLAS_SIZE, Art};
use ash::vk;
use layout::{Generation, Info, Instance, View};
use sb4_perf::stats::{Frame, FrameStats, generated_flags};
use sb4_settings::PerformanceOverlay;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Compiled from `shaders/overlay.wgsl` by `cargo run -p sb4-shaders`.
static SHADER: &[u8] = include_bytes!("../../shaders/overlay.spv");

/// Most rectangles drawn in a frame.
const MAX_INSTANCES: usize = 8192;
/// How often the numbers are read afresh, so that they can be read.
const REFRESH: Duration = Duration::from_millis(250);
/// Frames the graph can show.
const GRAPH_FRAMES: usize = 1024;

/// An image to draw on: what it is, and how it was last used (moved to drawing from there), or
/// `None` when it is already a colour attachment ready to be drawn on. Drawn on, it is left a
/// colour attachment.
pub struct Canvas {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub extent: vk::Extent2D,
    pub format: vk::Format,
    pub before: Option<(vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2)>,
}

/// A colour attachment being drawn on, as the overlay leaves its canvas.
pub fn attachment() -> (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2) {
    (
        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
        vk::AccessFlags2::COLOR_ATTACHMENT_WRITE | vk::AccessFlags2::COLOR_ATTACHMENT_READ,
    )
}

/// What the renderer tells the overlay about the frame it has just drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    /// Where the picture is in the window: left, top, right, bottom.
    pub picture: [f32; 4],
    pub internal: (u32, u32),
    pub msaa: u32,
    pub present: &'static str,
    /// The upscaler at work, by its short name, if one is.
    pub upscaler: Option<&'static str>,
}

enum State {
    Idle,
    Loading(Receiver<std::result::Result<Art, String>>),
    Ready(Box<Drawer>),
    Failed,
}

pub struct Overlay {
    mode: PerformanceOverlay,
    files: PathBuf,
    state: State,
    stats: FrameStats,
    last_present_us: Option<u64>,
    /// Pictures drawn since the last one counted as shown: the screen's count (frame generation's)
    /// can run a picture or two behind what was handed over, and is then caught up with.
    drawn_unshown: u32,
    /// The maker of the frame generation at work ("FSR", "DLSS"), if there is one.
    generator: Option<&'static str>,
    refresh_ms: Option<f32>,
    /// Draws and triangles of the frame drawn last.
    counts: (u32, u64),
    info: Info,
    text: Vec<Instance>,
    /// The graph drawn last, kept until the numbers are read again while frame generation is at
    /// work.
    graph: Vec<Instance>,
    shown: Option<(View, PerformanceOverlay)>,
    refreshed: Instant,
    vram: Option<(u64, u64)>,
    vram_read: Option<Instant>,
    /// The settings menu's screen, while open.
    menu: Option<Page>,
    /// Paints it, once there is something to paint; `None` too when that failed.
    painter: Option<Painter>,
    painter_failed: bool,
    tags: TagLayer,
    bar: BarLayer,
    coop: CoopLayer,
    /// Pictures for it, until the painter is made.
    textures: Vec<egui::TexturesDelta>,
    /// The pixels per point it was last drawn at on the window and on the headset's screen, and
    /// when.
    menu_scales: [Option<(f32, Instant)>; 2],
}

/// The other players' name tags, under everything else the overlay draws.
#[derive(Default)]
struct TagLayer {
    /// What lays them out and paints them, from the first time there are any.
    tools: Option<(NameTags, Painter)>,
    failed: bool,
    page: Option<Page>,
    /// The size of the picture drawn last, in pixels.
    picture: [f32; 2],
}

impl TagLayer {
    fn poll(&mut self, gpu: &Gpu, alloc: &mut Allocator, setup: vk::CommandBuffer, files: &std::path::Path) {
        self.page = None;
        if self.failed || (self.tools.is_none() && !crate::name_tags::any()) {
            return;
        }
        if let Err(e) = self.lay_out(gpu, alloc, setup, files) {
            eprintln!("[render] the name tags cannot be shown: {e}");
            self.failed = true;
            self.page = None;
        }
    }

    fn lay_out(&mut self, gpu: &Gpu, alloc: &mut Allocator, setup: vk::CommandBuffer, files: &std::path::Path) -> Result<()> {
        if self.tools.is_none() {
            self.tools = Some((NameTags::new(files), Painter::new(gpu)?));
        }
        let Some((tags, painter)) = &mut self.tools else { return Ok(()) };
        let (page, textures) = tags.page(self.picture);
        painter.queue(textures);
        painter.upload(gpu, alloc, setup)?;
        self.page = page;
        Ok(())
    }
}

/// The power-up bar, over the name tags.
#[derive(Default)]
struct BarLayer {
    tools: Option<(PowerUpBar, Painter)>,
    failed: bool,
    page: Option<Page>,
    /// The size of the picture last told to the bar's clicks.
    told: [f32; 2],
}

impl BarLayer {
    fn poll(&mut self, gpu: &Gpu, alloc: &mut Allocator, setup: vk::CommandBuffer, files: &std::path::Path, picture: [f32; 2]) {
        self.page = None;
        if self.failed || (self.tools.is_none() && !crate::power_up_bar::usable()) {
            return;
        }
        if let Err(e) = self.lay_out(gpu, alloc, setup, files, picture) {
            eprintln!("[render] the power-up bar cannot be shown: {e}");
            self.failed = true;
            self.page = None;
        }
    }

    fn lay_out(&mut self, gpu: &Gpu, alloc: &mut Allocator, setup: vk::CommandBuffer, files: &std::path::Path, picture: [f32; 2]) -> Result<()> {
        if self.tools.is_none() {
            self.tools = Some((PowerUpBar::new(), Painter::new(gpu)?));
        }
        let Some((bar, painter)) = &mut self.tools else { return Ok(()) };
        let (page, textures) = bar.page(files, picture);
        painter.queue(textures);
        painter.upload(gpu, alloc, setup)?;
        self.page = page;
        Ok(())
    }

    /// The game's picture is this big now: where the bar's buttons are depends on it.
    fn set_picture(&mut self, picture: [f32; 2]) {
        if picture != self.told {
            self.told = picture;
            crate::power_up_bar::set_picture(picture);
        }
    }
}

/// The player list, the chat and the notices, over the power-up bar.
#[derive(Default)]
struct CoopLayer {
    tools: Option<(CoopPanel, Painter)>,
    failed: bool,
    page: Option<Page>,
    /// The chat box had the keyboard when last looked.
    typing: bool,
}

impl CoopLayer {
    fn poll(&mut self, gpu: &Gpu, alloc: &mut Allocator, setup: vk::CommandBuffer, files: &std::path::Path, picture: [f32; 2], menu: bool) {
        self.page = None;
        self.read_keys();
        if self.failed || menu || (self.tools.is_none() && !crate::coop_panel::any()) {
            return;
        }
        if let Err(e) = self.lay_out(gpu, alloc, setup, files, picture) {
            eprintln!("[render] the player list and the chat cannot be shown: {e}");
            self.failed = true;
            self.page = None;
        }
    }

    /// The list is shown while its key is held, and the game hears no key while the chat is open.
    fn read_keys(&mut self) {
        let held = crate::coop_panel::in_session() && sb4_input::action_held(sb4_settings::Action::PlayerList);
        crate::coop_panel::set_list_held(held);
        let typing = crate::coop_panel::chat_open();
        if typing != self.typing {
            self.typing = typing;
            sb4_input::typing(typing);
        }
    }

    fn lay_out(&mut self, gpu: &Gpu, alloc: &mut Allocator, setup: vk::CommandBuffer, files: &std::path::Path, picture: [f32; 2]) -> Result<()> {
        if self.tools.is_none() {
            self.tools = Some((CoopPanel::new(gpu.limits.max_image_dimension2_d as usize), Painter::new(gpu)?));
        }
        let Some((panel, painter)) = &mut self.tools else { return Ok(()) };
        let (page, textures) = panel.page(files, picture);
        painter.queue(textures);
        painter.upload(gpu, alloc, setup)?;
        self.page = page;
        Ok(())
    }
}

/// A surface that has not drawn the settings menu for this long no longer decides its size.
const MENU_SCALE_FRESH: Duration = Duration::from_millis(500);

/// What drawing needs, once the art is in the GPU.
struct Drawer {
    art: Art,
    atlas: Image,
    sampler: vk::Sampler,
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    shader: vk::ShaderModule,
    /// One for each format drawn on (the window's and the headset's screen's).
    pipelines: Vec<(vk::Format, vk::Pipeline)>,
    instances: Vec<HostBuffer>,
}

impl Overlay {
    /// `files` is the game's `files` folder; `refresh_hz` the monitor's refresh rate.
    pub fn new(files: PathBuf, mode: PerformanceOverlay, refresh_hz: Option<u32>) -> Overlay {
        let mut overlay = Overlay {
            mode: PerformanceOverlay::Off,
            files,
            state: State::Idle,
            stats: FrameStats::default(),
            last_present_us: None,
            drawn_unshown: 0,
            generator: None,
            refresh_ms: refresh_hz.filter(|hz| *hz > 0).map(|hz| 1000.0 / hz as f32),
            counts: (0, 0),
            info: Info::default(),
            text: Vec::new(),
            graph: Vec::new(),
            shown: None,
            refreshed: Instant::now(),
            vram: None,
            vram_read: None,
            menu: None,
            painter: None,
            painter_failed: false,
            tags: TagLayer::default(),
            bar: BarLayer::default(),
            coop: CoopLayer::default(),
            textures: Vec::new(),
            menu_scales: [None; 2],
        };
        overlay.set_mode(mode);
        overlay
    }

    /// Starts reading the pictures, unless they are read or being read already.
    fn load_art(&mut self) {
        if !matches!(self.state, State::Idle) {
            return;
        }
        let (tx, rx) = channel();
        let files = self.files.clone();
        let spawned = std::thread::Builder::new().name("overlay-art".into()).spawn(move || {
            let _ = tx.send(Art::load(&files));
        });
        if spawned.is_ok() {
            self.state = State::Loading(rx);
        } else {
            eprintln!("[render] overlay: could not start loading its pictures");
            self.state = State::Failed;
            sb4_perf::set_mode(sb4_perf::OFF);
        }
    }

    /// Takes the settings menu's latest egui frame: the screen to show (or none), and its pictures.
    pub fn set_menu(&mut self, frame: MenuFrame) {
        match &mut self.painter {
            Some(painter) => painter.queue(frame.textures),
            None if !self.painter_failed => self.textures.push(frame.textures),
            None => {}
        }
        if frame.page.is_none() {
            self.menu_scales = [None; 2];
        }
        // (Nothing can draw it: none is held as shown.)
        self.menu = frame.page.filter(|_| !self.painter_failed);
    }

    /// The settings menu could not be drawn (see `poll_menu`), and will not be.
    pub fn menu_failed(&self) -> bool {
        self.painter_failed
    }

    /// The settings menu is open and can be drawn.
    pub fn menu_ready(&self) -> bool {
        self.menu.is_some() && self.painter.is_some()
    }

    /// Whether what there is to draw is the settings menu, not a touch screen's controls.
    pub fn settings_open(&self) -> bool {
        self.menu.as_ref().is_some_and(|page| !page.whole) && self.painter.is_some()
    }

    /// The most pixels per point the settings menu was drawn at lately, on the window or the
    /// headset's screen: what egui lays it out for.
    pub fn menu_pixels_per_point(&self) -> Option<f32> {
        let most = self.menu_scales.iter().flatten().filter(|(_, at)| at.elapsed() < MENU_SCALE_FRESH).map(|&(s, _)| s).fold(0.0, f32::max);
        (most > 0.0).then_some(most)
    }

    pub fn mode(&self) -> PerformanceOverlay {
        self.mode
    }

    /// Whether frame times are being recorded: not while off, and not once the pictures proved unusable, as nothing could show them.
    pub fn measuring(&self) -> bool {
        self.mode != PerformanceOverlay::Off && !matches!(self.state, State::Failed)
    }

    /// Whether there is anything but the settings menu to draw.
    pub fn drawing(&self) -> bool {
        self.performing() || self.tags.page.is_some() || self.bar.page.is_some() || self.coop.page.is_some()
    }

    /// Whether the performance overlay is on and can be drawn.
    fn performing(&self) -> bool {
        self.measuring() && matches!(self.state, State::Ready(_))
    }

    pub fn set_mode(&mut self, mode: PerformanceOverlay) {
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        self.shown = None;
        if !self.measuring() {
            sb4_perf::set_mode(sb4_perf::OFF);
            self.stats.clear();
            self.last_present_us = None;
            return;
        }
        sb4_perf::set_mode(match mode {
            PerformanceOverlay::Off => sb4_perf::OFF,
            PerformanceOverlay::Fps => sb4_perf::FPS,
            PerformanceOverlay::Dev => sb4_perf::DEV,
        });
        sb4_perf::system::name_render_thread();
        sb4_perf::system::start_sampler();
        self.load_art();
    }

    /// Records that a frame was presented, having taken `cpu_ms` of the render thread's work and
    /// `wait_ms` of its waiting, and drew `draws` draws of `triangles` triangles. `pictures`: the
    /// pictures the screen has been given since the one counted last, 2 with frame generation (one
    /// made between this frame and the one before) and none when its count has not caught up
    /// yet. They are counted each with its share of the time since, and the newest of them is
    /// the one drawn here.
    pub fn presented(&mut self, cpu_ms: f32, wait_ms: f32, draws: u32, triangles: u64, pictures: u32) {
        let now = sb4_perf::now_us();
        self.counts = (draws, triangles);
        self.drawn_unshown += 1;
        if pictures == 0 {
            // Counted with the next report, over the time between.
            return;
        }
        if let Some(before) = self.last_present_us {
            let interval_ms = (now - before) as f32 / 1000.0 / pictures as f32;
            let flags = generated_flags(pictures, self.drawn_unshown);
            for (n, generated) in flags.into_iter().enumerate().rev() {
                let behind = pictures as usize - 1 - n;
                let at_us = now - (behind as f64 * f64::from(interval_ms) * 1000.0) as u64;
                self.stats.push(Frame { at_us, interval_ms, cpu_ms, wait_ms, generated });
            }
        }
        self.drawn_unshown = 0;
        self.last_present_us = Some(now);
    }

    /// Frame generation by `maker` is at work, or `None` where there is none.
    pub fn set_generator(&mut self, maker: Option<&'static str>) {
        self.generator = maker;
    }

    /// The graphics card's time on a frame presented at `at_us`.
    pub fn gpu_time(&mut self, at_us: u64, ms: f32) {
        self.stats.push_gpu(at_us, ms);
    }

    /// Takes the loaded pictures into the GPU once the loading thread has them, and what egui
    /// changed of the settings menu's pictures.
    pub fn poll(&mut self, gpu: &Gpu, alloc: &mut Allocator, setup: vk::CommandBuffer) {
        self.poll_menu(gpu, alloc, setup);
        self.tags.poll(gpu, alloc, setup, &self.files);
        self.bar.poll(gpu, alloc, setup, &self.files, self.tags.picture);
        let menu = self.settings_open();
        self.coop.poll(gpu, alloc, setup, &self.files, self.tags.picture, menu);
        let State::Loading(rx) = &self.state else { return };
        let art = match rx.try_recv() {
            Ok(art) => art,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("the loading thread ended early".into()),
        };
        self.state = match art.and_then(|art| Drawer::new(gpu, alloc, art, setup)) {
            Ok(drawer) => State::Ready(Box::new(drawer)),
            Err(e) => {
                eprintln!("[render] the performance overlay cannot be shown: {e}");
                sb4_perf::set_mode(sb4_perf::OFF);
                self.stats.clear();
                self.last_present_us = None;
                State::Failed
            }
        };
    }

    fn poll_menu(&mut self, gpu: &Gpu, alloc: &mut Allocator, setup: vk::CommandBuffer) {
        if self.painter.is_none() && !self.painter_failed && (!self.textures.is_empty() || self.menu.is_some()) {
            match Painter::new(gpu) {
                Ok(painter) => self.painter = Some(painter),
                Err(e) => {
                    eprintln!("[render] the settings menu cannot be shown: {e}");
                    self.painter_failed = true;
                    self.textures.clear();
                }
            }
        }
        let Some(painter) = &mut self.painter else { return };
        for delta in self.textures.drain(..) {
            painter.queue(delta);
        }
        if let Err(e) = painter.upload(gpu, alloc, setup) {
            eprintln!("[render] the settings menu cannot be shown: {e}");
            if let Some(painter) = self.painter.take() {
                // Frames still being drawn may use what it holds.
                if let Err(e) = gpu.wait_idle() {
                    eprintln!("[render] waiting for the GPU: {e}");
                }
                painter.destroy(gpu, alloc);
            }
            self.painter_failed = true;
            self.menu = None;
        }
    }

    /// Frame slot `slot` is free again: what the settings menu's painting kept for it can go.
    pub fn slot_ready(&mut self, gpu: &Gpu, alloc: &mut Allocator, slot: usize) -> Result<()> {
        if let Some((_, painter)) = &mut self.tags.tools {
            painter.slot_ready(gpu, alloc, slot, self.tags.page.as_ref())?;
        }
        if let Some((_, painter)) = &mut self.bar.tools {
            painter.slot_ready(gpu, alloc, slot, self.bar.page.as_ref())?;
        }
        if let Some((_, painter)) = &mut self.coop.tools {
            painter.slot_ready(gpu, alloc, slot, self.coop.page.as_ref())?;
        }
        match &mut self.painter {
            Some(painter) => painter.slot_ready(gpu, alloc, slot, self.menu.as_ref()),
            None => Ok(()),
        }
    }

    /// The window is on a monitor with this refresh rate now.
    pub fn set_refresh_rate(&mut self, hz: Option<u32>) {
        self.refresh_ms = hz.filter(|hz| *hz > 0).map(|hz| 1000.0 / hz as f32);
    }

    /// Fills `info` with what is measured now.
    fn refresh(&mut self, gpu: &Gpu, facts: &Facts) {
        let now = sb4_perf::now_us();
        let summary = self.stats.summary(now);
        let game = sb4_perf::game_frames(now.saturating_sub(sb4_perf::stats::RECENT_US));
        let game_fps = match (game.first(), game.last()) {
            (Some(a), Some(b)) if game.len() > 1 && b.at_us > a.at_us => (game.len() - 1) as f32 * 1_000_000.0 / (b.at_us - a.at_us) as f32,
            _ => 0.0,
        };
        let mean = |f: fn(&sb4_perf::GameFrame) -> u32| if game.is_empty() { 0.0 } else { game.iter().map(|g| f(g) as f32).sum::<f32>() / game.len() as f32 / 1000.0 };
        let system = sb4_perf::system::latest();
        if self.vram_read.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
            self.vram = gpu.vram_usage();
            self.vram_read = Some(Instant::now());
        }
        // The system's own figure where it has one (Windows' is the game's, a Mac's the whole
        // card's), else the card's busy time for the game over wall time.
        let gpu_usage = system.gpu_usage.or_else(|| self.stats.gpu_busy_share(now, 2_000_000).map(|s| s * 100.0));
        let generation = match self.generator {
            None => Generation::Off,
            Some(maker) if summary.generated_share > 0.05 && summary.drawn_fps > 0.0 => Generation::On(maker, summary.fps_now / summary.drawn_fps),
            Some(maker) => Generation::Paused(maker),
        };
        self.info = Info {
            summary,
            generation,
            game_fps,
            game_ms: mean(|g| g.busy_us),
            blocked_ms: mean(|g| g.blocked_us),
            system,
            gpu_usage,
            vram: self.vram,
            internal: facts.internal,
            shown: ((facts.picture[2] - facts.picture[0]).round() as u32, (facts.picture[3] - facts.picture[1]).round() as u32),
            upscaler: facts.upscaler,
            msaa: facts.msaa,
            present: facts.present,
            draws: self.counts.0,
            triangles: self.counts.1,
        };
    }

    /// Draws the overlay on `canvas`, the window's size: the swapchain image, which holds the
    /// finished picture, or with HDR the interface's own layer. Returns whether anything was
    /// drawn; if so the canvas is left a colour attachment, and if not, as it was.
    pub fn record(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, slot: usize, mut canvas: Canvas, facts: &Facts) -> Result<bool> {
        let view = View { width: canvas.extent.width as f32, height: canvas.extent.height as f32, picture: facts.picture };
        let [left, top, right, bottom] = facts.picture;
        self.tags.picture = [right - left, bottom - top];
        self.bar.set_picture(self.tags.picture);
        let performance = self.performing();
        let menu = self.menu_ready();
        if !performance && !menu && self.tags.page.is_none() && self.bar.page.is_none() && self.coop.page.is_none() {
            return Ok(false);
        }
        if let (Some(page), Some((_, painter))) = (&self.tags.page, &mut self.tags.tools) {
            painter.draw(gpu, cmd, slot, &canvas, facts.picture, page)?;
            canvas.before = Some(attachment());
        }
        if let (Some(page), Some((_, painter))) = (&self.bar.page, &mut self.bar.tools) {
            painter.draw(gpu, cmd, slot, &canvas, facts.picture, page)?;
            canvas.before = Some(attachment());
        }
        if let (Some(page), Some((_, painter))) = (&self.coop.page, &mut self.coop.tools) {
            painter.draw(gpu, cmd, slot, &canvas, facts.picture, page)?;
            canvas.before = Some(attachment());
        }
        if performance {
            self.record_performance(gpu, cmd, slot, &canvas, view, facts)?;
            // The settings menu is drawn over it, in a pass of its own.
            canvas.before = Some(attachment());
        }
        if let (true, Some(page), Some(painter)) = (menu, &self.menu, &mut self.painter) {
            if page.whole {
                painter.draw(gpu, cmd, slot, &canvas, [0.0, 0.0, view.width, view.height], page)?;
            } else {
                self.menu_scales[0] = Some((painter.draw(gpu, cmd, slot, &canvas, facts.picture, page)?, Instant::now()));
            }
        }
        Ok(true)
    }

    /// HDR calibration: the test patches of the settings menu's page, if it is open and has
    /// any, placed on a window whose picture is at `picture` (left, top, right, bottom, in pixels).
    pub fn patches(&self, picture: [f32; 4]) -> Vec<crate::painter::Patch> {
        let Some(page) = self.menu.as_ref().filter(|_| self.painter.is_some()) else { return Vec::new() };
        let (origin, scale) = crate::painter::placement(picture, page.size);
        let place = |patch: &crate::painter::Patch| {
            let [x0, y0, x1, y1] = patch.rect;
            let rect = [origin[0] + x0 * scale, origin[1] + y0 * scale, origin[0] + x1 * scale, origin[1] + y1 * scale].map(f32::round);
            crate::painter::Patch { rect, ..*patch }
        };
        page.patches.iter().map(place).collect()
    }

    /// Draws the frame-rate counter or the developer panel on `canvas`.
    fn record_performance(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, slot: usize, canvas: &Canvas, view: View, facts: &Facts) -> Result<()> {
        if self.shown != Some((view, self.mode)) || self.refreshed.elapsed() >= REFRESH {
            self.refresh(gpu, facts);
            self.graph.clear();
            self.refreshed = Instant::now();
            self.shown = Some((view, self.mode));
            let State::Ready(drawer) = &self.state else { return Ok(()) };
            self.text = match self.mode {
                PerformanceOverlay::Fps => layout::fps_counter(&drawer.art, &view, self.info.summary.fps_now, &self.info),
                PerformanceOverlay::Dev => layout::dev_panel(&drawer.art, &view, &self.info),
                PerformanceOverlay::Off => Vec::new(),
            };
        }
        let State::Ready(drawer) = &mut self.state else { return Ok(()) };
        // The graph moves a bar along with every picture shown. Frame generation makes the pictures
        // between from what the game's two pictures hold, graph and all, and would draw its bars
        // twice, blended; so while it generates the graph is made once with the numbers and kept
        // as it is, the same in both pictures it is made from (and in the one made between).
        let hold = matches!(self.info.generation, Generation::On(..));
        if !hold || self.graph.is_empty() {
            self.graph = if self.mode == PerformanceOverlay::Dev {
                layout::dev_graph(&drawer.art, &view, &self.stats.last_intervals(GRAPH_FRAMES), self.refresh_ms)
            } else {
                Vec::new()
            };
        }
        let graph = &self.graph;
        drawer.draw(gpu, cmd, slot, canvas, [&self.text, graph, &[]])
    }

    /// Draws the settings menu, if open, over the whole of `canvas` (the game's picture on the
    /// headset's screen). Returns whether it drew.
    pub fn record_menu(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, slot: usize, canvas: &Canvas) -> Result<bool> {
        let (Some(page), Some(painter)) = (&self.menu, &mut self.painter) else { return Ok(false) };
        let (w, h) = (canvas.extent.width as f32, canvas.extent.height as f32);
        self.menu_scales[1] = Some((painter.draw(gpu, cmd, slot, canvas, [0.0, 0.0, w, h], page)?, Instant::now()));
        Ok(true)
    }

    /// Frees what the GPU holds. The GPU must be idle.
    pub fn destroy(&mut self, gpu: &Gpu, alloc: &mut Allocator) {
        if let State::Ready(drawer) = std::mem::replace(&mut self.state, State::Idle) {
            drawer.destroy(gpu, alloc);
        }
        if let Some(painter) = self.painter.take() {
            painter.destroy(gpu, alloc);
        }
        if let Some((_, painter)) = self.tags.tools.take() {
            painter.destroy(gpu, alloc);
        }
        if let Some((_, painter)) = self.bar.tools.take() {
            painter.destroy(gpu, alloc);
        }
        if let Some((_, painter)) = self.coop.tools.take() {
            painter.destroy(gpu, alloc);
        }
    }
}

impl Drawer {
    fn new(gpu: &Gpu, alloc: &mut Allocator, art: Art, setup: vk::CommandBuffer) -> Result<Drawer> {
        let extent = vk::Extent2D { width: ATLAS_SIZE, height: ATLAS_SIZE };
        let atlas = gpu.create_image(
            alloc,
            vk::Format::R8G8B8A8_UNORM,
            extent,
            ATLAS_LEVELS,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        )?;
        // What is made from here on goes into the drawer as it is made (none until then): a step
        // that fails lets go of what was made before it.
        let mut drawer = Drawer {
            art,
            atlas,
            sampler: vk::Sampler::null(),
            set_layout: vk::DescriptorSetLayout::null(),
            layout: vk::PipelineLayout::null(),
            shader: vk::ShaderModule::null(),
            pipelines: Vec::new(),
            instances: Vec::new(),
        };
        match drawer.finish(gpu, setup) {
            Ok(()) => Ok(drawer),
            Err(e) => {
                drawer.destroy(gpu, alloc);
                Err(e)
            }
        }
    }

    /// The rest of [`Drawer::new`]: the atlas filled, and what draws with it.
    fn finish(&mut self, gpu: &Gpu, setup: vk::CommandBuffer) -> Result<()> {
        let d = &gpu.device;
        let (art, atlas) = (&self.art, &self.atlas);
        let total: usize = art.mips.iter().map(Vec::len).sum();
        let mut staging = gpu.create_host_buffer(total as u64, vk::BufferUsageFlags::TRANSFER_SRC)?;
        let mut regions = Vec::new();
        let mut offset = 0usize;
        for (level, mip) in art.mips.iter().enumerate() {
            staging.write(offset, mip);
            let size = ATLAS_SIZE >> level;
            regions.push(
                vk::BufferImageCopy::default()
                    .buffer_offset(offset as u64)
                    .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).mip_level(level as u32).layer_count(1))
                    .image_extent(vk::Extent3D { width: size, height: size, depth: 1 }),
            );
            offset += mip.len();
        }
        let upload = crate::renderer::Renderer::one_off(gpu, setup, |cmd| {
            let none = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::NONE, vk::AccessFlags2::NONE);
            let dst = (vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::PipelineStageFlags2::COPY, vk::AccessFlags2::TRANSFER_WRITE);
            let read = (vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::PipelineStageFlags2::FRAGMENT_SHADER, vk::AccessFlags2::SHADER_SAMPLED_READ);
            barrier(d, cmd, atlas.image, vk::ImageAspectFlags::COLOR, none, dst);
            unsafe { d.cmd_copy_buffer_to_image(cmd, staging.buffer, atlas.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &regions) };
            barrier(d, cmd, atlas.image, vk::ImageAspectFlags::COLOR, dst, read);
        });
        gpu.destroy_host_buffer(&mut staging);
        upload?;

        self.sampler = unsafe {
            d.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .max_lod((ATLAS_LEVELS - 1) as f32),
                None,
            )
        }
        .map_err(|e| format!("create overlay sampler: {e}"))?;
        let binding = |n: u32, kind: vk::DescriptorType| {
            vk::DescriptorSetLayoutBinding::default().binding(n).descriptor_type(kind).descriptor_count(1).stage_flags(vk::ShaderStageFlags::FRAGMENT)
        };
        let bindings = [binding(0, vk::DescriptorType::SAMPLED_IMAGE), binding(1, vk::DescriptorType::SAMPLER)];
        self.set_layout = unsafe {
            d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR).bindings(&bindings),
                None,
            )
        }
        .map_err(|e| format!("create overlay descriptor set layout: {e}"))?;
        let ranges = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::VERTEX).size(8)];
        let set_layouts = [self.set_layout];
        self.layout = unsafe { d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts).push_constant_ranges(&ranges), None) }
            .map_err(|e| format!("create overlay pipeline layout: {e}"))?;
        let code = ash::util::read_spv(&mut std::io::Cursor::new(SHADER)).map_err(|e| format!("read overlay shader: {e}"))?;
        self.shader = unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) }
            .map_err(|e| format!("create overlay shader module: {e}"))?;
        for _ in 0..crate::renderer::FRAMES_IN_FLIGHT {
            self.instances.push(gpu.create_host_buffer((MAX_INSTANCES * std::mem::size_of::<Instance>()) as u64, vk::BufferUsageFlags::VERTEX_BUFFER)?);
        }
        Ok(())
    }

    fn pipeline(&mut self, gpu: &Gpu, format: vk::Format) -> Result<vk::Pipeline> {
        if let Some(&(_, pipeline)) = self.pipelines.iter().find(|(f, _)| *f == format) {
            return Ok(pipeline);
        }
        let d = &gpu.device;
        let stages = [
            vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(self.shader).name(c"vs_overlay"),
            vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::FRAGMENT).module(self.shader).name(c"fs_overlay"),
        ];
        let bindings = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(std::mem::size_of::<Instance>() as u32)
            .input_rate(vk::VertexInputRate::INSTANCE)];
        let attribute = |location: u32, format: vk::Format, offset: u32| {
            vk::VertexInputAttributeDescription::default().location(location).binding(0).format(format).offset(offset)
        };
        let attributes = [
            attribute(0, vk::Format::R32G32B32A32_SFLOAT, 0),
            attribute(1, vk::Format::R32G32B32A32_SFLOAT, 16),
            attribute(2, vk::Format::R8G8B8A8_UNORM, 32),
            attribute(3, vk::Format::R8G8B8A8_UNORM, 36),
        ];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default().vertex_binding_descriptions(&bindings).vertex_attribute_descriptions(&attributes);
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default().polygon_mode(vk::PolygonMode::FILL).cull_mode(vk::CullModeFlags::NONE).line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let attachments = [vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let formats = [format];
        let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&multisample)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(self.layout)
            .push_next(&mut rendering);
        let pipeline = unsafe { d.create_graphics_pipelines(vk::PipelineCache::null(), &[info], None) }
            .map_err(|(_, e)| format!("create overlay pipeline: {e}"))?[0];
        self.pipelines.push((format, pipeline));
        Ok(pipeline)
    }

    fn draw(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, slot: usize, canvas: &Canvas, parts: [&[Instance]; 3]) -> Result<()> {
        let d = &gpu.device;
        let pipeline = self.pipeline(gpu, canvas.format)?;
        let slots = self.instances.len();
        let buffer = &mut self.instances[slot % slots];
        let mut count = 0;
        for part in parts {
            let part = &part[..part.len().min(MAX_INSTANCES - count)];
            // SAFETY: `Instance` is plain data (`repr(C)`, no padding).
            let bytes = unsafe { std::slice::from_raw_parts(part.as_ptr().cast::<u8>(), std::mem::size_of_val(part)) };
            buffer.write(count * std::mem::size_of::<Instance>(), bytes);
            count += part.len();
        }
        if let Some(before) = canvas.before {
            barrier(d, cmd, canvas.image, vk::ImageAspectFlags::COLOR, before, attachment());
        }
        let color = [vk::RenderingAttachmentInfo::default()
            .image_view(canvas.view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: canvas.extent };
        let info = vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&color);
        let image_info = [vk::DescriptorImageInfo::default().image_view(self.atlas.view).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let sampler_info = [vk::DescriptorImageInfo::default().sampler(self.sampler)];
        let writes = [
            vk::WriteDescriptorSet::default().dst_binding(0).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&image_info),
            vk::WriteDescriptorSet::default().dst_binding(1).descriptor_type(vk::DescriptorType::SAMPLER).image_info(&sampler_info),
        ];
        let size = [canvas.extent.width as f32, canvas.extent.height as f32];
        // SAFETY: recording into `cmd`, which is in the recording state; every handle is live.
        unsafe {
            d.cmd_begin_rendering(cmd, &info);
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
            d.cmd_set_viewport(cmd, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: size[0], height: size[1], min_depth: 0.0, max_depth: 1.0 }]);
            d.cmd_set_scissor(cmd, 0, &[area]);
            d.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::VERTEX, 0, std::slice::from_raw_parts(size.as_ptr().cast::<u8>(), 8));
            gpu.push_fn.cmd_push_descriptor_set(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &writes);
            d.cmd_bind_vertex_buffers(cmd, 0, &[buffer.buffer], &[0]);
            d.cmd_draw(cmd, 6, count as u32, 0, 0);
            d.cmd_end_rendering(cmd);
        }
        Ok(())
    }

    fn destroy(mut self, gpu: &Gpu, alloc: &mut Allocator) {
        let d = &gpu.device;
        unsafe {
            for (_, pipeline) in self.pipelines.drain(..) {
                d.destroy_pipeline(pipeline, None);
            }
            d.destroy_shader_module(self.shader, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
            d.destroy_sampler(self.sampler, None);
        }
        for buffer in &mut self.instances {
            gpu.destroy_host_buffer(buffer);
        }
        gpu.destroy_image(alloc, &self.atlas);
    }
}
