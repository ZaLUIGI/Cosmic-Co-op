//! VR through OpenXR: finds the headset's runtime, makes the session on the renderer's Vulkan
//! device, and runs the headset's frame loop, the images the room and the screen are drawn into,
//! and the controllers.
//!
//! The runtime decides the pace in VR: [`Session::wait`] returns when it is time to draw the
//! next frame, and says when that frame will be seen.
#![deny(unsafe_op_in_unsafe_fn)]

/// `eprintln!`, but a log that cannot be written (the disk is full) ends nothing: std's own fails
/// the program there.
macro_rules! say {
    ($($arg:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

mod controls;
mod loader;
mod screen;

pub use controls::Reading;
pub use openxr::{Fovf, Posef, Quaternionf, Vector3f};
pub use screen::Screen;

use ash::vk;
use ash::vk::Handle;
use openxr as xr;
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, String>;

fn fail(what: &'static str) -> impl Fn(xr::sys::Result) -> String {
    move |e| format!("VR: {what}: {e}")
}

/// The image format everything the headset shows is drawn in: the game's colours are already
/// sRGB, so they are copied in as they are.
const FORMAT: vk::Format = vk::Format::R8G8B8A8_SRGB;

const VIEWS: xr::ViewConfigurationType = xr::ViewConfigurationType::PRIMARY_STEREO;

/// The headset's runtime and the headset.
pub struct Xr {
    instance: xr::Instance,
    system: xr::SystemId,
    /// What the runtime calls itself (SteamVR, Oculus, ...) and the headset.
    pub runtime_name: String,
    pub headset_name: String,
    views: Vec<xr::ViewConfigurationView>,
    blend: xr::EnvironmentBlendMode,
    cylinder: bool,
    clock: bool,
    /// Never let go: the runtime's library stays loaded while the process runs.
    _runtime: loader::Runtime,
}

/// The Vulkan objects the renderer made, which the session draws with.
#[derive(Clone, Copy, Debug)]
pub struct Vulkan {
    pub instance: vk::Instance,
    pub physical_device: vk::PhysicalDevice,
    pub device: vk::Device,
    pub queue_family: u32,
}

impl Xr {
    /// Finds the runtime and the headset, or says why there is none: each runtime of
    /// [`loader::candidates`] in turn, the server chosen in the settings first, until one has a
    /// headset. A runtime that cannot draw with Vulkan or sees no headset gives way to the next.
    pub fn new(server: sb4_settings::VrServer) -> Result<Xr> {
        let mut first_error = None;
        for candidate in loader::candidates(server)? {
            let tried = loader::load(&candidate).and_then(Xr::with_runtime);
            match tried {
                Ok(xr) => {
                    say!("VR: {} ({}), runtime {}", xr.runtime_name, candidate.who, candidate.manifest.display());
                    return Ok(xr);
                }
                Err(e) => {
                    say!("VR: {} ({}): {e}", candidate.who, candidate.manifest.display());
                    first_error.get_or_insert(e);
                }
            }
        }
        Err(first_error.unwrap_or_else(|| "no VR runtime could be used".into()))
    }

    /// The headset, through a runtime loaded.
    fn with_runtime(runtime: loader::Runtime) -> Result<Xr> {
        let entry = unsafe { xr::Entry::from_get_instance_proc_addr(runtime.get_instance_proc_addr, &()) }
            .map_err(|e| format!("the VR runtime {} would not start: {e}", runtime.name))?;
        let available = entry.enumerate_extensions().map_err(fail("list the runtime's extensions"))?;
        if !available.khr_vulkan_enable2 {
            return Err(format!("the VR runtime {} cannot draw with Vulkan", runtime.name));
        }
        let mut extensions = xr::ExtensionSet::default();
        extensions.khr_vulkan_enable2 = true;
        extensions.khr_composition_layer_cylinder = available.khr_composition_layer_cylinder;
        // The runtime's clock read as this process's: Windows' performance counter, or Linux's
        // monotonic clock.
        #[cfg(windows)]
        {
            extensions.khr_win32_convert_performance_counter_time = available.khr_win32_convert_performance_counter_time;
        }
        #[cfg(not(windows))]
        {
            extensions.khr_convert_timespec_time = available.khr_convert_timespec_time;
        }
        let app = xr::ApplicationInfo {
            application_name: "sb4-recomp",
            application_version: 1,
            engine_name: "sb4-recomp",
            engine_version: 1,
            api_version: xr::Version::new(1, 0, 0),
        };
        let instance = entry.create_instance(&app, &extensions, &[], &()).map_err(|e| format!("the VR runtime {} would not start: {e}", runtime.name))?;
        let system = instance.system(xr::FormFactor::HEAD_MOUNTED_DISPLAY).map_err(|e| match e {
            xr::sys::Result::ERROR_FORM_FACTOR_UNAVAILABLE => format!("{} sees no headset: connect it and wake it up", runtime.name),
            e => format!("{} has no headset: {e}", runtime.name),
        })?;
        let headset_name = instance.system_properties(system).map(|p| p.system_name).unwrap_or_default();
        let views = instance.enumerate_view_configuration_views(system, VIEWS).map_err(fail("the headset's views"))?;
        if views.len() != 2 {
            return Err("VR: the headset does not show one picture to each eye".into());
        }
        let blends = instance.enumerate_environment_blend_modes(system, VIEWS).map_err(fail("the headset's blend modes"))?;
        let blend = match blends.first() {
            _ if blends.contains(&xr::EnvironmentBlendMode::OPAQUE) => xr::EnvironmentBlendMode::OPAQUE,
            Some(first) => *first,
            None => return Err("VR: the headset names no way to show a picture (no blend mode)".into()),
        };
        let requirements = instance.graphics_requirements::<xr::Vulkan>(system).map_err(fail("Vulkan requirements"))?;
        let min = requirements.min_api_version_supported;
        if min.major() > 1 || (min.major() == 1 && min.minor() > 3) {
            return Err(format!("VR: {} needs Vulkan {}.{}; this game uses 1.3", runtime.name, min.major(), min.minor()));
        }
        Ok(Xr {
            cylinder: extensions.khr_composition_layer_cylinder,
            #[cfg(windows)]
            clock: extensions.khr_win32_convert_performance_counter_time,
            #[cfg(not(windows))]
            clock: extensions.khr_convert_timespec_time,
            runtime_name: runtime.name.clone(),
            headset_name,
            instance,
            system,
            views,
            blend,
            _runtime: runtime,
        })
    }

    /// The size each eye's picture is drawn at, as the runtime recommends it.
    pub fn recommended_eye_size(&self) -> (u32, u32) {
        let v = &self.views[0];
        (v.recommended_image_rect_width, v.recommended_image_rect_height)
    }

    /// The largest size each eye's picture may be.
    pub fn max_eye_size(&self) -> (u32, u32) {
        let v = &self.views[0];
        (v.max_image_rect_width, v.max_image_rect_height)
    }

    /// Makes the Vulkan instance through the runtime, which adds what it needs to `info`.
    pub fn create_vulkan_instance(&self, entry: &ash::Entry, info: &vk::InstanceCreateInfo) -> Result<ash::Instance> {
        let gipa = entry.static_fn().get_instance_proc_addr;
        let raw = unsafe {
            self.instance.create_vulkan_instance(self.system, std::mem::transmute(gipa), info as *const vk::InstanceCreateInfo as *const _)
        }
        .map_err(fail("start Vulkan"))?
        .map_err(|e| format!("VR: start Vulkan: {}", vk::Result::from_raw(e)))?;
        Ok(unsafe { ash::Instance::load(entry.static_fn(), vk::Instance::from_raw(raw as u64)) })
    }

    /// The GPU the headset is on.
    pub fn vulkan_physical_device(&self, instance: &ash::Instance) -> Result<vk::PhysicalDevice> {
        let raw = unsafe { self.instance.vulkan_graphics_device(self.system, instance.handle().as_raw() as _) }.map_err(fail("find the headset's GPU"))?;
        Ok(vk::PhysicalDevice::from_raw(raw as u64))
    }

    /// Makes the Vulkan device through the runtime, which adds what it needs to `info`.
    pub fn create_vulkan_device(
        &self,
        entry: &ash::Entry,
        instance: &ash::Instance,
        physical_device: vk::PhysicalDevice,
        info: &vk::DeviceCreateInfo,
    ) -> Result<ash::Device> {
        let gipa = entry.static_fn().get_instance_proc_addr;
        let raw = unsafe {
            self.instance.create_vulkan_device(
                self.system,
                std::mem::transmute(gipa),
                physical_device.as_raw() as _,
                info as *const vk::DeviceCreateInfo as *const _,
            )
        }
        .map_err(fail("open the GPU"))?
        .map_err(|e| format!("VR: open the GPU: {}", vk::Result::from_raw(e)))?;
        Ok(unsafe { ash::Device::load(instance.fp_v1_0(), vk::Device::from_raw(raw as u64)) })
    }

    /// Starts the session on the renderer's Vulkan device.
    pub fn session(&self, vulkan: Vulkan) -> Result<Session> {
        let unattached = controls::Controls::actions(&self.instance)?;
        let info = xr::vulkan::SessionCreateInfo {
            instance: vulkan.instance.as_raw() as _,
            physical_device: vulkan.physical_device.as_raw() as _,
            device: vulkan.device.as_raw() as _,
            queue_family_index: vulkan.queue_family,
            queue_index: 0,
        };
        let (session, waiter, stream) = unsafe { self.instance.create_session::<xr::Vulkan>(self.system, &info) }.map_err(fail("start the session"))?;
        let formats = session.enumerate_swapchain_formats().map_err(fail("image formats"))?;
        if !formats.contains(&(FORMAT.as_raw() as u32)) {
            return Err("VR: the runtime cannot show RGBA sRGB images".into());
        }
        let controls = unattached.attach(&session)?;
        let local = session.create_reference_space(xr::ReferenceSpaceType::LOCAL, xr::Posef::IDENTITY).map_err(fail("the seat's space"))?;
        let seat = session.create_reference_space(xr::ReferenceSpaceType::LOCAL, xr::Posef::IDENTITY).map_err(fail("the seat's space"))?;
        let head = session.create_reference_space(xr::ReferenceSpaceType::VIEW, xr::Posef::IDENTITY).map_err(fail("the head's space"))?;
        Ok(Session {
            instance: self.instance.clone(),
            session,
            waiter,
            stream,
            local,
            seat,
            head,
            controls,
            eyes: None,
            screen: None,
            events: xr::EventDataBuffer::new(),
            running: false,
            focused: false,
            recenter: true,
            blend: self.blend,
            cylinder: self.cylinder,
            clock: self.clock,
        })
    }
}

/// Where the session stands, from [`Session::poll`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Not showing anything yet (or for now): nothing to draw.
    Waiting,
    /// Frames are wanted. `focused`: the player is looking at this, not the runtime's menu.
    Running { focused: bool },
    /// The runtime is closing the game's session, or the headset was lost: stop.
    Exit,
}

/// One eye's view for a frame, in the seat's space (metres).
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub pose: Posef,
    pub fov: Fovf,
}

/// A frame the runtime asked for: when it will be seen, and whether to draw it.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    state: xr::FrameState,
    /// When the frame will be on the headset's screens.
    pub shown_at: Instant,
    pub draw: bool,
}

/// Images the headset shows, drawn into by the renderer.
struct Chain {
    swapchain: xr::Swapchain<xr::Vulkan>,
    images: Vec<vk::Image>,
    size: (u32, u32),
    acquired: bool,
}

impl Chain {
    fn new(session: &xr::Session<xr::Vulkan>, size: (u32, u32)) -> Result<Chain> {
        let swapchain = session
            .create_swapchain(&xr::SwapchainCreateInfo {
                create_flags: xr::SwapchainCreateFlags::EMPTY,
                usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT | xr::SwapchainUsageFlags::TRANSFER_DST,
                format: FORMAT.as_raw() as u32,
                sample_count: 1,
                width: size.0,
                height: size.1,
                face_count: 1,
                array_size: 1,
                mip_count: 1,
            })
            .map_err(fail("make the headset's images"))?;
        let images = swapchain.enumerate_images().map_err(fail("the headset's images"))?.into_iter().map(vk::Image::from_raw).collect();
        Ok(Chain { swapchain, images, size, acquired: false })
    }

    /// The next image to draw into, once the headset is done with it. It comes in the layout
    /// for drawing into, and must go back in it.
    fn acquire(&mut self) -> Result<vk::Image> {
        let index = self.swapchain.acquire_image().map_err(fail("take an image"))?;
        self.swapchain.wait_image(xr::Duration::INFINITE).map_err(fail("wait for an image"))?;
        self.acquired = true;
        Ok(self.images[index as usize])
    }

    /// Hands the image back, once the commands that draw into it have gone to the GPU.
    fn release(&mut self) -> Result<()> {
        if std::mem::take(&mut self.acquired) {
            self.swapchain.release_image().map_err(fail("hand back an image"))?;
        }
        Ok(())
    }

    fn rect(&self) -> xr::Rect2Di {
        xr::Rect2Di {
            offset: xr::Offset2Di { x: 0, y: 0 },
            extent: xr::Extent2Di { width: self.size.0 as i32, height: self.size.1 as i32 },
        }
    }
}

/// The game's session with the headset.
pub struct Session {
    instance: xr::Instance,
    session: xr::Session<xr::Vulkan>,
    waiter: xr::FrameWaiter,
    stream: xr::FrameStream<xr::Vulkan>,
    /// The runtime's seated space, the seat's (the runtime's, turned and moved to where the
    /// view was last put straight), and the head's.
    local: xr::Space,
    seat: xr::Space,
    head: xr::Space,
    controls: controls::Controls,
    eyes: Option<[Chain; 2]>,
    screen: Option<Chain>,
    events: xr::EventDataBuffer,
    running: bool,
    focused: bool,
    /// Put the view straight at the next frame (the first one does).
    recenter: bool,
    blend: xr::EnvironmentBlendMode,
    cylinder: bool,
    clock: bool,
}

impl Session {
    /// Handles what the runtime has said since last time: starts and stops showing frames.
    pub fn poll(&mut self) -> Result<Status> {
        while let Some(event) = self.instance.poll_event(&mut self.events).map_err(fail("read the runtime's events"))? {
            use xr::Event;
            match event {
                Event::SessionStateChanged(change) => match change.state() {
                    xr::SessionState::READY => {
                        self.session.begin(VIEWS).map_err(fail("start showing"))?;
                        self.running = true;
                        self.recenter = true;
                    }
                    xr::SessionState::STOPPING => {
                        self.session.end().map_err(fail("stop showing"))?;
                        self.running = false;
                    }
                    xr::SessionState::FOCUSED => self.focused = true,
                    xr::SessionState::VISIBLE => self.focused = false,
                    xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => return Ok(Status::Exit),
                    _ => {}
                },
                Event::InstanceLossPending(_) => return Ok(Status::Exit),
                // The runtime put the view straight itself (its own recentre): follow it.
                // (The seat's own space alone: a play area drawn again moves the stage's.)
                Event::ReferenceSpaceChangePending(change) => self.recenter |= change.reference_space_type() == xr::ReferenceSpaceType::LOCAL,
                _ => {}
            }
        }
        Ok(if self.running { Status::Running { focused: self.focused } } else { Status::Waiting })
    }

    /// Waits until it is time to draw the next frame, and starts it.
    pub fn wait(&mut self) -> Result<Frame> {
        let state = self.waiter.wait().map_err(fail("wait for the headset"))?;
        self.stream.begin().map_err(fail("start a frame"))?;
        let shown_at = self.instant(state.predicted_display_time).unwrap_or_else(|| Instant::now() + duration(state.predicted_display_period));
        Ok(Frame { state, shown_at, draw: state.should_render })
    }

    /// The runtime's time as this process's clock tells it.
    fn instant(&self, time: xr::Time) -> Option<Instant> {
        if !self.clock {
            return None;
        }
        let now = self.instance.now().ok()?;
        let ahead = time.as_nanos() - now.as_nanos();
        Some(if ahead >= 0 { Instant::now() + Duration::from_nanos(ahead as u64) } else { Instant::now() - Duration::from_nanos(ahead.unsigned_abs()) })
    }

    /// Puts the view straight at the next frame: the screen goes in front of where the player
    /// is looking, at their eye height.
    pub fn recenter(&mut self) {
        self.recenter = true;
    }

    /// The eyes' views for `frame`, in the seat's space; `None` while the headset is not
    /// tracked.
    pub fn views(&mut self, frame: &Frame) -> Result<Option<[View; 2]>> {
        let time = frame.state.predicted_display_time;
        if std::mem::take(&mut self.recenter) && !self.straighten(time)? {
            self.recenter = true;
        }
        let (flags, views) = self.session.locate_views(VIEWS, time, &self.seat).map_err(fail("find the eyes"))?;
        if !flags.contains(xr::ViewStateFlags::ORIENTATION_VALID) || views.len() < 2 {
            return Ok(None);
        }
        Ok(Some([0, 1].map(|i| View { pose: views[i].pose, fov: views[i].fov })))
    }

    /// Makes the seat's space face where the head faces (turning about the vertical only),
    /// from where the head is. False if the head is not tracked now.
    fn straighten(&mut self, time: xr::Time) -> Result<bool> {
        let head = self.head.locate(&self.local, time).map_err(fail("find the head"))?;
        let valid = xr::SpaceLocationFlags::POSITION_VALID | xr::SpaceLocationFlags::ORIENTATION_VALID;
        if !head.location_flags.contains(valid) {
            return Ok(false);
        }
        let forward = controls::rotate(head.pose.orientation, [0.0, 0.0, -1.0]);
        let yaw = (-forward[0]).atan2(-forward[2]);
        let orientation = xr::Quaternionf { x: 0.0, y: (yaw / 2.0).sin(), z: 0.0, w: (yaw / 2.0).cos() };
        let pose = xr::Posef { orientation, position: head.pose.position };
        self.seat = self.session.create_reference_space(xr::ReferenceSpaceType::LOCAL, pose).map_err(fail("the seat's space"))?;
        Ok(true)
    }

    /// Reads the controllers for `frame`, pointing at `screen`, and rumbles the right one if
    /// `rumble`.
    /// VR's full dive: the right stick across turns the player instead of pressing the D-pad's
    /// left and right ([`Reading::turn`]).
    pub fn set_turning(&mut self, on: bool) {
        self.controls.turning = on;
    }

    /// VR's full dive: where the head is that the screen (the panel) goes with, in the seat's
    /// space, and the turn of it the screen is turned by, as a quaternion (x, y, z, w), for where
    /// the pointer meets it; zero and `None` for the seat's own.
    pub fn set_pointer_from(&mut self, from: [f32; 3], turn: Option<[f32; 4]>) {
        (self.controls.pointer_from, self.controls.pointer_turn) = (from, turn);
    }

    pub fn controls(&mut self, frame: &Frame, screen: &Screen, rumble: bool) -> Reading {
        if !self.focused {
            self.controls.rumble(&self.session, false);
            self.controls.release();
            return Reading::default();
        }
        self.controls.rumble(&self.session, rumble);
        self.controls.read(&self.session, &self.seat, frame.state.predicted_display_time, screen)
    }

    /// The next image for `eye`'s picture, `size` in pixels (made afresh when the size changes).
    pub fn eye_image(&mut self, eye: usize, size: (u32, u32)) -> Result<vk::Image> {
        if self.eyes.as_ref().is_none_or(|e| e[0].size != size) {
            self.eyes = None;
            self.eyes = Some([Chain::new(&self.session, size)?, Chain::new(&self.session, size)?]);
        }
        self.eyes.as_mut().map(|e| &mut e[eye]).ok_or_else(|| "VR: no eye images".to_string())?.acquire()
    }

    /// Whether [`Self::eye_image`] or [`Self::screen_image`] with these sizes would make the
    /// images afresh, letting the old go: the GPU must be done with them first.
    pub fn resizes(&self, eye: (u32, u32), screen: Option<(u32, u32)>) -> bool {
        let eyes = self.eyes.as_ref().is_some_and(|e| e[0].size != eye);
        let screen = screen.is_some_and(|size| self.screen.as_ref().is_some_and(|s| s.size != size));
        eyes || screen
    }

    /// The next image for the screen's picture, `size` in pixels (made afresh when the size
    /// changes).
    pub fn screen_image(&mut self, size: (u32, u32)) -> Result<vk::Image> {
        if self.screen.as_ref().is_none_or(|s| s.size != size) {
            self.screen = None;
            self.screen = Some(Chain::new(&self.session, size)?);
        }
        self.screen.as_mut().ok_or_else(|| "VR: no screen image".to_string())?.acquire()
    }

    /// Hands back the images drawn into this frame (once their commands have gone to the GPU).
    pub fn release(&mut self) -> Result<()> {
        for chain in self.eyes.iter_mut().flatten().chain(self.screen.iter_mut()) {
            chain.release()?;
        }
        Ok(())
    }

    /// Ends the frame: the room seen from `views` (if drawn) and the screen in it.
    pub fn end(&mut self, frame: &Frame, views: Option<&[View; 2]>, screen: Option<&Screen>) -> Result<()> {
        self.release()?;
        let time = frame.state.predicted_display_time;
        if !frame.draw {
            return self.stream.end(time, self.blend, &[]).map_err(fail("end a frame"));
        }
        let identity = xr::Quaternionf { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };
        let projection_views = match (views, &self.eyes) {
            (Some(views), Some(eyes)) => Some([0, 1].map(|i| {
                xr::CompositionLayerProjectionView::new().pose(views[i].pose).fov(views[i].fov).sub_image(
                    xr::SwapchainSubImage::new().swapchain(&eyes[i].swapchain).image_rect(eyes[i].rect()).image_array_index(0),
                )
            })),
            _ => None,
        };
        let projection = projection_views.as_ref().map(|v| xr::CompositionLayerProjection::new().space(&self.seat).views(v));
        let (mut quad, mut cylinder) = (None, None);
        if let (Some(screen), Some(chain)) = (screen, &self.screen) {
            let [x, y, z] = screen.layer_position();
            let pose = xr::Posef { orientation: identity, position: xr::Vector3f { x, y, z } };
            let sub = || xr::SwapchainSubImage::new().swapchain(&chain.swapchain).image_rect(chain.rect()).image_array_index(0);
            match (screen.radius, screen.arc(), self.cylinder) {
                (Some(radius), Some(arc), true) => {
                    cylinder = Some(
                        xr::CompositionLayerCylinderKHR::new()
                            .space(&self.seat)
                            .eye_visibility(xr::EyeVisibility::BOTH)
                            .sub_image(sub())
                            .pose(pose)
                            .radius(radius)
                            .central_angle(arc)
                            .aspect_ratio(screen.width / screen.height),
                    );
                }
                _ => {
                    // A flat screen; also a curved one where the runtime draws no curves.
                    let pose = xr::Posef { orientation: identity, position: xr::Vector3f { x: 0.0, y: screen.lift, z: -screen.distance } };
                    quad = Some(
                        xr::CompositionLayerQuad::new()
                            .space(&self.seat)
                            .eye_visibility(xr::EyeVisibility::BOTH)
                            .sub_image(sub())
                            .pose(pose)
                            .size(xr::Extent2Df { width: screen.width, height: screen.height }),
                    );
                }
            }
        }
        let mut layers: Vec<&xr::CompositionLayerBase<'_, xr::Vulkan>> = Vec::with_capacity(2);
        if let Some(p) = &projection {
            layers.push(p);
        }
        if let Some(q) = &quad {
            layers.push(q);
        }
        if let Some(c) = &cylinder {
            layers.push(c);
        }
        self.stream.end(time, self.blend, &layers).map_err(fail("end a frame"))
    }
}

fn duration(d: xr::Duration) -> Duration {
    Duration::from_nanos(d.as_nanos().max(0) as u64)
}
