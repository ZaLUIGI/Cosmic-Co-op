//! Upscalers that work over time (AMD FSR 3.1, Intel XeSS, NVIDIA DLSS): the game is drawn smaller than the
//! window, and each picture shown is built from it and the upscaler's own history, which it
//! follows by the motion of what the pictures show.
//!
//! What the renderer gives an upscaler, for the region of the render target the display copy
//! takes:
//!
//! - the picture, after the copy's own filter and gamma;
//! - depth, 0 near to 1 far (not reversed, not infinite), as the hardware has it;
//! - motion vectors, in render-target pixels, from where a pixel's surface is to where it was in
//!   the picture shown before, without this picture's jitter (see `motion_out` in the uber
//!   shader, and [`crate::interpolate::Between`] for where it was);
//! - a mask of how little to trust the pictures before (1 over the interface);
//! - this picture's jitter, a part of a pixel across and down ([`jitter`]), which every draw is
//!   shifted by;
//! - whether to forget the pictures before (a cut, a new size, a first picture).
//!
//! Each kit is its maker's own program, fetched when the game is built (`sb4 build`, pinned by
//! hash, never kept in the repository) and loaded only where it is there (see [`crate::kits`]):
//! without it the setting is not offered and the picture is drawn as ever. DLSS comes through
//! NVIDIA Streamline ([`kits::dlss`]). Besides the kits, the development aid [`Backend::Stretch`]
//! (`SB4_UPSCALER=stretch`) only stretches the picture, to try the rest of the way without one.

use crate::gpu::{Allocator, Gpu, Image, barrier, barriers};
use crate::fsr3;
use crate::kits::{self, dlss, ffx, xess};
use crate::linear::LinearPass;
use crate::moved::{self, MovedPass};
use crate::sky_albedo::SkyAlbedoPass;
use crate::steady::{Drawn, Steady};
use ash::vk;
use std::path::Path;

/// Motion vectors' format: x and y in render-target pixels.
pub(crate) const MOTION_FORMAT: vk::Format = vk::Format::R16G16_SFLOAT;
/// How little to trust the pictures before, 0 to 1.
pub(crate) const REACTIVE_FORMAT: vk::Format = vk::Format::R8_UNORM;

/// Where an upscaler's work is done.
pub(crate) enum Backend {
    /// Development aid: the picture stretched to the window's size, nothing more.
    Stretch,
    /// AMD FSR 3.1 or FSR 4, through the FidelityFX SDK's loader (see [`Backend::network`]).
    Fsr(std::sync::Arc<ffx::Ffx>),
    /// AMD FSR 3.1's upscaler as the renderer's own compute passes ([`fsr3`]): where AMD's program
    /// is not there (Linux, macOS, a Windows build that did not fetch it), or when asked for.
    OwnFsr,
    /// Intel XeSS.
    Xess(xess::Xess),
    /// NVIDIA DLSS, through NVIDIA Streamline (shared with its frame generation, which is
    /// Streamline's too).
    Dlss(std::rc::Rc<dlss::Dlss>),
    /// Apple's MetalFX, on a Mac ([`crate::metalfx`]): run apart from the picture's Vulkan
    /// commands, which the renderer splits around it.
    MetalFx,
}

impl Backend {
    /// The backend for `upscaler` from the settings, with its kit's program loaded from `kits`,
    /// where it is there: none otherwise, which is said. With `dlss_generation`, DLSS's is
    /// started with its frame generation asked for. `SB4_UPSCALER=stretch` asks for the
    /// development aid whatever the settings say.
    pub(crate) fn find(upscaler: sb4_settings::Upscaler, kits: Option<&Path>, dlss_generation: bool) -> Option<Backend> {
        if std::env::var("SB4_UPSCALER").is_ok_and(|v| v == "stretch") {
            return Some(Backend::Stretch);
        }
        let fsr = matches!(upscaler, sb4_settings::Upscaler::Fsr | sb4_settings::Upscaler::Fsr4);
        if fsr && (std::env::var_os("SB4_FSR_OWN").is_some() || kits.and_then(kits::fsr_program).is_none()) {
            if upscaler == sb4_settings::Upscaler::Fsr4 {
                eprintln!("[render] FSR 4 is on in the settings, and AMD's program for it is not there: FSR 3.1, the game's own passes of it, in its place");
            }
            return Some(Backend::OwnFsr);
        }
        if upscaler == sb4_settings::Upscaler::MetalFx {
            if cfg!(target_os = "macos") {
                return Some(Backend::MetalFx);
            }
            eprintln!("[render] MetalFX is on in the settings, but it is Apple's, part of macOS: drawn without it");
            return None;
        }
        let program = match upscaler {
            sb4_settings::Upscaler::Off => return None,
            sb4_settings::Upscaler::Fsr | sb4_settings::Upscaler::Fsr4 => kits.and_then(kits::fsr_program),
            sb4_settings::Upscaler::Xess => kits.and_then(kits::xess_program),
            sb4_settings::Upscaler::Dlss => kits.and_then(kits::dlss_program),
            sb4_settings::Upscaler::MetalFx => None,
        };
        let Some(program) = program else {
            let flag = match upscaler {
                sb4_settings::Upscaler::Xess => "--xess",
                sb4_settings::Upscaler::Dlss => "--dlss",
                _ => "--fsr",
            };
            eprintln!("[render] {} is on in the settings, but its kit was not fetched (`sb4 build {flag}` fetches it): drawn without it", upscaler.label());
            return None;
        };
        let loaded = match upscaler {
            sb4_settings::Upscaler::Fsr => ffx::Ffx::load(&program, ffx::Generation::Three).map(|ffx| Backend::Fsr(std::sync::Arc::new(ffx))),
            sb4_settings::Upscaler::Fsr4 => ffx::Ffx::load(&program, ffx::Generation::Four).map(|ffx| Backend::Fsr(std::sync::Arc::new(ffx))),
            sb4_settings::Upscaler::Xess => xess::Xess::load(&program).map(Backend::Xess),
            _ => dlss::Dlss::load(&program, dlss_generation).map(|d| Backend::Dlss(std::rc::Rc::new(d))),
        };
        match loaded {
            Ok(backend) => Some(backend),
            // AMD's library there but not loading (on Linux a C++ runtime or driver it lacks, say):
            // FSR is the game's own passes then, as where there is none.
            Err(e) if fsr => {
                eprintln!("[render] {}: {e}: the game's own passes instead", upscaler.label());
                Some(Backend::OwnFsr)
            }
            Err(e) => {
                eprintln!("[render] {}: {e}: drawn without it", upscaler.label());
                None
            }
        }
    }

    pub(crate) fn label(&self) -> &'static str {
        match self {
            Backend::Stretch => "stretch (development aid)",
            Backend::Fsr(_) if self.network() => "AMD FSR 4",
            Backend::Fsr(_) => "AMD FSR 3.1",
            Backend::OwnFsr => "AMD FSR 3.1 (the port's own passes)",
            Backend::Xess(_) => "Intel XeSS",
            Backend::Dlss(_) => "NVIDIA DLSS",
            Backend::MetalFx => "Apple MetalFX",
        }
    }

    /// Its name, short, for the frame-rate counter.
    pub(crate) fn short(&self) -> &'static str {
        match self {
            Backend::Stretch => "Stretch",
            Backend::Fsr(_) if self.network() => "FSR 4",
            // (The game's own passes are FSR 3.1 too: the long label tells them apart.)
            Backend::Fsr(_) | Backend::OwnFsr => "FSR 3.1",
            Backend::Xess(_) => "XeSS",
            Backend::Dlss(_) => "DLSS",
            Backend::MetalFx => "MetalFX",
        }
    }

    /// The upscaler is FSR 4: a network, which takes the card several times as long as FSR 3.1
    /// (2.4 ms a picture against 0.6 on a Radeon RX 7900 XT, 2283x898 to 3424x1346).
    pub(crate) fn network(&self) -> bool {
        matches!(self, Backend::Fsr(ffx) if ffx.generation() == ffx::Generation::Four)
    }

    /// FSR 4 is asked for and is not what runs: `None` where that is not known yet, or nothing asks for it.
    pub(crate) fn lacks_four(&self) -> Option<bool> {
        match self {
            Backend::Fsr(ffx) => ffx.lacks_four(),
            _ => None,
        }
    }

    /// What the kit needs of the Vulkan instance and device beyond the game's own, if anything.
    pub(crate) fn needs(&self) -> Option<&dyn crate::gpu::KitNeeds> {
        match self {
            Backend::Xess(xess) => Some(xess),
            Backend::Fsr(ffx) => Some(ffx.as_ref()),
            Backend::Dlss(dlss) => Some(dlss.as_ref()),
            Backend::Stretch | Backend::OwnFsr | Backend::MetalFx => None,
        }
    }

    /// With FSR, starts making its upscaler for pictures drawn at `input` and shown at `output`
    /// on a thread of its own: it takes more than a second, which the game's first picture would
    /// otherwise wait for (see [`Warming`]).
    pub(crate) fn warm_up(&self, gpu: &Gpu, input: vk::Extent2D, output: vk::Extent2D, debug: bool, hdr: bool) -> Option<Warming> {
        let Backend::Fsr(ffx) = self else { return None };
        let (maker, instance, device, physical) = (ffx.clone(), gpu.instance.clone(), gpu.device.handle(), gpu.physical);
        let made = std::thread::Builder::new()
            .name("fsr-start".into())
            .spawn(move || maker.upscaler(&instance, device, physical, input, output, debug, hdr))
            .ok()?;
        Some(Warming { sizes: (input, output), hdr, ffx: ffx.clone(), made: Made::Making(made) })
    }

    /// Shuts the kit down for good, where it has to be before the device goes (Streamline,
    /// once the swapchain is gone).
    pub(crate) fn shut_down(&self) {
        if let Backend::Dlss(dlss) = self {
            dlss.shut_down();
        }
    }

    /// The kit's work keeps the card busy for longer than the render thread takes for a picture
    /// (500 to 650 µs at 1920×1080, against 170 to 260): see the wait for the frame before in
    /// `Renderer::render_pass_now`.
    pub(crate) fn holds_the_card(&self) -> bool {
        matches!(self, Backend::Xess(_) | Backend::Dlss(_))
    }

    /// The kit is given an exposure (1): FSR says each picture it has none, and DLSS would
    /// otherwise work one out.
    fn takes_exposure(&self) -> bool {
        matches!(self, Backend::Fsr(_) | Backend::Dlss(_))
    }

    /// The format the kit is given the mask in: Streamline knows no `R8_UNORM`, so DLSS has it
    /// as 16-bit floats.
    fn mask_format(&self) -> vk::Format {
        if matches!(self, Backend::Dlss(_)) { vk::Format::R16_SFLOAT } else { REACTIVE_FORMAT }
    }
}

/// A kit's upscaler, made for one pair of sizes (XeSS's is readied again for others).
enum Engine {
    Fsr(ffx::Context),
    Own(fsr3::Context),
    Xess(xess::Context),
    Dlss(dlss::Context),
    /// MetalFX: the Metal side of the device, and the scaler, made at the first picture it is
    /// given (it is made for its images' formats).
    #[cfg(target_os = "macos")]
    MetalFx(crate::metalfx::Metal, Option<crate::metalfx::Scaler>),
}

/// A picture for MetalFX, which only a Mac has ([`Upscale::take_metal_job`]).
#[cfg(target_os = "macos")]
pub(crate) type MetalJob = crate::metalfx::Job;
#[cfg(not(target_os = "macos"))]
pub(crate) type MetalJob = ();

/// How the inputs, the output (written by a kit where its format is the kit's), the kit's own
/// output and the exposure are made.
const INPUT_USAGE: vk::ImageUsageFlags =
    vk::ImageUsageFlags::from_raw(vk::ImageUsageFlags::TRANSFER_DST.as_raw() | vk::ImageUsageFlags::TRANSFER_SRC.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw());
const KIT_OUTPUT_USAGE: vk::ImageUsageFlags =
    vk::ImageUsageFlags::from_raw(vk::ImageUsageFlags::STORAGE.as_raw() | vk::ImageUsageFlags::TRANSFER_SRC.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw());
/// How the render target's single-sample images and the motion targets are made, as well as for
/// drawing into (see `create_efb` and [`MotionTargets::new`]).
const TARGET_USAGE: vk::ImageUsageFlags = INPUT_USAGE;
const GUIDE_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(vk::ImageUsageFlags::STORAGE.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw());
const EXPOSURE_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(vk::ImageUsageFlags::SAMPLED.as_raw() | vk::ImageUsageFlags::TRANSFER_DST.as_raw());

/// An image's layout, and the stages and accesses that use it so.
type Held = (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2);

/// How the renderer holds the images an upscaler is given and gives back: the picture and the
/// output ready to be copied from, the motion vectors and depth attachments.
const SRC_READ: Held = (vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_READ);
const ATTACHMENT: Held = (
    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
    vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
    vk::AccessFlags2::from_raw(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE.as_raw() | vk::AccessFlags2::COLOR_ATTACHMENT_READ.as_raw()),
);
const DEPTH_ATTACHMENT: Held = (
    vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
    vk::PipelineStageFlags2::from_raw(vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS.as_raw() | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS.as_raw()),
    vk::AccessFlags2::from_raw(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE.as_raw() | vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ.as_raw()),
);

/// The kit's pictures for each of the screen's refreshes: enough that each refresh shows one of them or
/// one made a moment after.
const PER_REFRESH: f64 = 1.5;

/// The least time from one of the kit's pictures to the next.
pub(crate) fn kit_interval(refresh_rate: Option<u32>) -> std::time::Duration {
    std::time::Duration::from_secs_f64(1.0 / (PER_REFRESH * f64::from(refresh_rate.unwrap_or(60).clamp(60, 1000))))
}

/// How long a window's size stays the same before a kit's upscaler is made for it.
const SETTLES: std::time::Duration = std::time::Duration::from_millis(150);

/// The camera a kit is told of when the frame's projection gave none.
pub(crate) const SOME_CAMERA: Camera = Camera { near: 10.0, far: 100_000.0, fov_y: 0.785 };

/// The format a kit is given the picture in, and makes its own in: FidelityFX has no 16-bit
/// normalised format, so a finer render target's picture goes to the kits as 16-bit floats.
fn kit_format(color_format: vk::Format) -> vk::Format {
    if color_format == vk::Format::R8G8B8A8_UNORM { color_format } else { vk::Format::R16G16B16A16_SFLOAT }
}

/// The `n`th number (from 1) of the Halton sequence in `base`, 0 to 1.
fn halton(mut n: u32, base: u32) -> f32 {
    let (mut f, mut r) = (1.0f32, 0.0f32);
    while n > 0 {
        f /= base as f32;
        r += f * (n % base) as f32;
        n /= base;
    }
    r
}

/// How many pictures the jitter takes to come round again: as many as the kits ask for at the
/// ratio of the window's size to the render target's (FSR's own rule, which XeSS's range takes).
pub(crate) fn phases(ratio: f32) -> u32 {
    ((8.0 * ratio * ratio).ceil() as u32).clamp(8, 72)
}

/// Picture `index`'s jitter: a part of a render-target pixel across and down (y down), each
/// -0.5 to 0.5, from the Halton sequences in 2 and 3.
pub(crate) fn jitter(index: u32, phases: u32) -> [f32; 2] {
    let n = index % phases.max(1) + 1;
    [halton(n, 2) - 0.5, halton(n, 3) - 0.5]
}

/// The size of the picture a kit is given, of `drawn` shown at `shown`: a render target a pixel
/// larger than the window's picture (rounding, at Native) gives only what is shown, as neither
/// kit takes a picture larger than the one it makes.
fn kit_input(drawn: vk::Extent2D, shown: vk::Extent2D) -> vk::Extent2D {
    vk::Extent2D { width: drawn.width.min(shown.width), height: drawn.height.min(shown.height) }
}

/// The camera, from the frame's projection: what the kits that ask for it are given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Camera {
    pub near: f32,
    pub far: f32,
    /// Vertical field of view, in radians.
    pub fov_y: f32,
}

impl Camera {
    /// From a perspective projection's parameters as the transform registers hold them
    /// (0x1020-0x1025): y's scale `p2` and depth's `p4`, `p5`. The hardware's depth is
    /// `-p4 - p5 / z` with the camera looking down -z, which is -1 at the near plane and 0 at
    /// the far one.
    pub(crate) fn from_projection(p2: f32, p4: f32, p5: f32) -> Option<Camera> {
        if !(p2 > 0.0) || p4 == 0.0 || p5 == 0.0 || p4 == 1.0 {
            return None;
        }
        let far = p5 / p4;
        let near = -p4 * far / (1.0 - p4);
        let fov_y = 2.0 * (1.0 / p2).atan();
        (near > 0.0 && far > near && near.is_finite() && far.is_finite()).then_some(Camera { near, far, fov_y })
    }
}

/// The render target's motion vectors and mask, drawn beside its colour while an upscaler is on.
pub(crate) struct MotionTargets {
    pub motion: Image,
    pub reactive: Image,
}

impl MotionTargets {
    pub(crate) fn new(gpu: &Gpu, alloc: &mut Allocator, extent: vk::Extent2D) -> Result<MotionTargets, String> {
        use vk::ImageUsageFlags as U;
        let usage = U::COLOR_ATTACHMENT | U::TRANSFER_SRC | U::TRANSFER_DST | U::SAMPLED;
        let motion = gpu.create_image(alloc, MOTION_FORMAT, extent, 1, usage, vk::ImageAspectFlags::COLOR)?;
        let reactive = match gpu.create_image(alloc, REACTIVE_FORMAT, extent, 1, usage, vk::ImageAspectFlags::COLOR) {
            Ok(image) => image,
            Err(e) => {
                gpu.destroy_image(alloc, &motion);
                return Err(e);
            }
        };
        Ok(MotionTargets { motion, reactive })
    }

    pub(crate) fn images(&self) -> [&Image; 2] {
        [&self.motion, &self.reactive]
    }
}

/// What one picture is upscaled with: the region of the render target's images, the size it
/// becomes, and the frame's facts.
pub(crate) struct Job {
    /// The region of the render target the display copy takes.
    pub src: vk::Rect2D,
    /// The size of the window's picture.
    pub output: vk::Extent2D,
    pub reset: bool,
    /// The jitter the draws had, the time since the picture before in milliseconds, and the
    /// camera.
    pub jitter: [f32; 2],
    pub frame_time: f32,
    pub camera: Option<Camera>,
    /// With the picture's light as the path tracer traced it, not denoised: what DLSS Ray
    /// Reconstruction denoises it by (albedo, specular albedo, normal and roughness), at the
    /// render target's size (the region `src` in them too). See [`Upscale::denoises`].
    pub guides: Option<[Guide; 3]>,
    /// What the picture's colour is multiplied by to read the signal (an HDR target holds it
    /// divided down).
    pub signal: f32,
}

/// An image of the path tracer's, as the upscaler is given it (in `GENERAL`, written by compute
/// shaders and read so).
#[derive(Clone, Copy)]
pub(crate) struct Guide {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub format: vk::Format,
    pub extent: vk::Extent2D,
}

impl Guide {
    pub(crate) fn of(image: &Image) -> Guide {
        Guide { image: image.image, view: image.view, format: image.format, extent: image.extent }
    }
}

/// One image a kit is given, and how it is held until then.
struct Given<'a> {
    image: &'a Image,
    aspect: vk::ImageAspectFlags,
    held: (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2),
}

/// FSR's upscaler being made before the first picture asks for it, with the sizes it is made for.
/// Dropped, it waits for its thread and lets go of what that made: a renderer that could not be
/// made drops its device next, which AMD's program would still be at work on.
pub(crate) struct Warming {
    sizes: (vk::Extent2D, vk::Extent2D),
    /// Made for an HDR picture (FSR 4 is given those another way).
    hdr: bool,
    ffx: std::sync::Arc<ffx::Ffx>,
    made: Made,
}

/// The upscaler made ahead: on its way, or here (`None` where its thread failed, or it was taken).
enum Made {
    Making(std::thread::JoinHandle<Result<ffx::Context, String>>),
    Here(Option<Result<ffx::Context, String>>),
}

impl Warming {
    /// Waits for it, if it is still on its way: which FSR runs is known from then on.
    fn settle(&mut self) {
        self.made = match std::mem::replace(&mut self.made, Made::Here(None)) {
            Made::Making(making) => Made::Here(making.join().ok()),
            here => here,
        };
    }

    /// It, waited for: whoever takes it lets go of it.
    fn context(&mut self) -> Option<ffx::Context> {
        self.settle();
        match &mut self.made {
            Made::Here(made) => made.take()?.ok(),
            Made::Making(_) => None,
        }
    }
}

impl Drop for Warming {
    fn drop(&mut self) {
        if let Some(context) = self.context() {
            self.ffx.destroy(context);
        }
    }
}

/// An upscaler at work: its backend, the images it takes and makes, and where it is in its
/// jitter.
pub(crate) struct Upscale {
    pub backend: Backend,
    /// The window's picture's size over the render target's, across and down.
    pub ratio: f32,
    /// Its inputs, copied out of the render target at the region's size: colour, depth, motion
    /// vectors and mask, each only where the kit cannot read the render target's own (see
    /// [`Upscale::copied`]); and its output, the window's picture's size.
    inputs: [Option<Image>; 4],
    output: Option<Image>,
    /// The sizes (drawn, shown) the kit's upscaler was made or readied for.
    engine_sizes: Option<(vk::Extent2D, vk::Extent2D)>,
    /// The sizes last asked for, and since when (none: from the start).
    asked: Option<((vk::Extent2D, vk::Extent2D), Option<std::time::Instant>)>,
    waits: bool,
    /// Development aid: the motion vectors and mask are written out, from the copies.
    dumps_motion: bool,
    /// The picture being drawn goes through the kit; otherwise it is the last upscaled one moved
    /// on (see [`Upscale::plan`]): the pass that does so, and the image it draws.
    whole: bool,
    between: Option<MovedPass>,
    moved: Option<Image>,
    /// With DLSS Ray Reconstruction: the pass that gives it the sky's colour as its albedo (see
    /// [`crate::sky_albedo`]), made with the first guides.
    sky_albedo: Option<SkyAlbedoPass>,
    /// The depth of the last picture the kit made (`kept_for`: of how much of the image), for what
    /// is in sight now and was hidden then to be told by.
    kept_depth: Option<Image>,
    /// And its colour as it was drawn, by which those between tell what has changed since.
    kept_color: Option<Image>,
    /// And its mask, by which they tell where it had a particle, which has moved on since.
    kept_mask: Option<Image>,
    kept_for: Option<vk::Extent2D>,
    /// Pictures may be made between the kit's (see [`Upscale::plan`]).
    may: bool,
    /// Development aid (`SB4_UPSCALE_EVERY=<n>`): every nth picture goes through the kit, whatever
    /// the time, in dumped frames too; and how many there were.
    every: Option<u32>,
    planned: u32,
    /// What a kit writes, where it cannot write the output itself (another format).
    kit_output: Option<Image>,
    /// FSR 4 on an HDR picture: the picture as linear light, which it is given, and the passes
    /// that make it and bring the kit's picture back (see [`crate::linear`]).
    linear: Option<Image>,
    linear_pass: Option<LinearPass>,
    /// FSR 4: what stands still in its picture is kept from flickering (see [`crate::steady`]); and
    /// that could not be made, so it is not tried again.
    steady: Option<Steady>,
    steady_failed: bool,
    /// The passes that give FSR 4 linear light could not be made: it is given none.
    linear_failed: bool,
    /// FSR's exposure: 1, as it takes it without one (but says so each picture when checking).
    exposure: Option<Image>,
    exposure_set: std::cell::Cell<bool>,
    engine: Option<Engine>,
    /// The pipelines of the port's own FSR, made with its first upscaler.
    own: Option<fsr3::Passes>,
    /// Development aid (`SB4_FSR_RCAS=<0 to 1>`): the port's own FSR sharpens its picture with
    /// RCAS, as AMD's does where asked (the game's own sharpening is the present pass's).
    rcas: Option<f32>,
    /// FSR's upscaler, made ahead for the sizes the first picture is expected to have.
    pub(crate) warming: Option<Warming>,
    /// The kits check what they are given, and say (with the validation layer).
    debug: bool,
    /// The kit is at work: its backend is a kit's, it has not failed, and it takes these sizes.
    active: bool,
    /// The kit failed as it ran: stretched from then on, as the development aid does.
    failed: bool,
    /// The sizes (drawn, shown) the kit could not be made or readied for: stretched while they
    /// last, and tried again at others.
    unfit: Option<(vk::Extent2D, vk::Extent2D)>,
    /// The size of the picture the kit is given: the region drawn, but never more than shown.
    kit_input: vk::Extent2D,
    /// The kit denoises the light too (DLSS Ray Reconstruction); and it could not, so it is
    /// not asked again.
    denoising: bool,
    denoise_failed: bool,
    /// The light is traced to be denoised by the kit where it can (the renderer's to say).
    pub(crate) wants_denoise: bool,
    /// Pictures upscaled so far, which picks the jitter.
    pub index: u32,
    /// Forget the pictures before at the next one (a cut, a new size, a first picture).
    pub reset: bool,
    pub last: Option<std::time::Instant>,
    /// MetalFX's picture, recorded for and not yet run (see [`Upscale::take_metal_job`]).
    #[cfg(target_os = "macos")]
    metal_job: std::cell::Cell<Option<crate::metalfx::Job>>,
}

impl Upscale {
    pub(crate) fn new(backend: Backend, ratio: f32, debug: bool) -> Upscale {
        eprintln!("[render] upscaler: {}, the game drawn {ratio}x smaller than the window", backend.label());
        let active = !matches!(backend, Backend::Stretch);
        Upscale {
            backend,
            ratio: ratio.max(1.0),
            inputs: [None, None, None, None],
            output: None,
            engine_sizes: None,
            asked: None,
            waits: false,
            dumps_motion: std::env::var_os("SB4_DUMP_MOTION").is_some(),
            whole: true,
            between: None,
            sky_albedo: None,
            moved: None,
            kept_depth: None,
            kept_color: None,
            kept_mask: None,
            kept_for: None,
            may: false,
            every: std::env::var("SB4_UPSCALE_EVERY").ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n > 0),
            planned: 0,
            kit_output: None,
            linear: None,
            linear_pass: None,
            steady: None,
            // (Development aid: `SB4_FSR4_STEADY=0` shows the network's picture as it is.)
            steady_failed: std::env::var("SB4_FSR4_STEADY").as_deref() == Ok("0"),
            linear_failed: false,
            exposure: None,
            exposure_set: std::cell::Cell::new(false),
            engine: None,
            own: None,
            rcas: std::env::var("SB4_FSR_RCAS").ok().and_then(|v| v.trim().parse().ok()),
            warming: None,
            debug,
            active,
            failed: false,
            unfit: None,
            kit_input: vk::Extent2D::default(),
            denoising: false,
            denoise_failed: false,
            wants_denoise: false,
            index: 0,
            reset: true,
            last: None,
            #[cfg(target_os = "macos")]
            metal_job: std::cell::Cell::new(None),
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn take_metal_job(&self) -> Option<MetalJob> {
        None
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn metal_values(&mut self) -> Option<(vk::Semaphore, u64, u64)> {
        None
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn metal_last(&self) -> Option<(vk::Semaphore, u64)> {
        None
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn run_metal(&mut self, _d: &ash::Device, _job: &MetalJob, _wait: u64, _signal: u64) {}

    /// With MetalFX, the picture its commands so far were recorded for, which the renderer runs
    /// once they are submitted ([`Upscale::run_metal`]), with the commands after it recorded
    /// apart.
    #[cfg(target_os = "macos")]
    pub(crate) fn take_metal_job(&self) -> Option<crate::metalfx::Job> {
        self.metal_job.take()
    }

    /// The semaphore and the value at which MetalFX is done with every picture it was given so
    /// far: a picture's first commands wait for it, as MetalFX reads the render target and
    /// writes the output in a queue of its own, which nothing else in Vulkan waits for. (Without
    /// that wait the next picture's drawing began while MetalFX still read the last: blocks of the
    /// top left of the picture came out black or noise, now and then, in Kachikochi Lava.)
    #[cfg(target_os = "macos")]
    pub(crate) fn metal_last(&self) -> Option<(vk::Semaphore, u64)> {
        let Some(Engine::MetalFx(metal, _)) = &self.engine else { return None };
        Some((metal.semaphore, metal.last())).filter(|&(_, value)| value > 0)
    }

    /// The semaphore MetalFX's work and the picture's Vulkan commands wait for each other by, and
    /// its next two values (see [`crate::metalfx`]).
    #[cfg(target_os = "macos")]
    pub(crate) fn metal_values(&mut self) -> Option<(vk::Semaphore, u64, u64)> {
        let Some(Engine::MetalFx(metal, _)) = &mut self.engine else { return None };
        let (wait, signal) = metal.next_values();
        Some((metal.semaphore, wait, signal))
    }

    /// Runs MetalFX on `job` once the shared semaphore reaches `wait`, and signals `signal` when
    /// it is done (the scaler is made at the first picture, for its images' formats). On a
    /// failure the semaphore is still signalled, so the picture's commands after it go on; the
    /// upscaler is then turned off from the next picture.
    #[cfg(target_os = "macos")]
    pub(crate) fn run_metal(&mut self, d: &ash::Device, job: &crate::metalfx::Job, wait: u64, signal: u64) {
        let (input, output) = (self.kit_input, self.output.as_ref().map_or(vk::Extent2D::default(), |o| o.extent));
        let Some(Engine::MetalFx(metal, scaler)) = &mut self.engine else { return };
        if scaler.as_ref().is_some_and(|s| !s.fits(input, output)) {
            *scaler = None;
        }
        let mut failed = None;
        if scaler.is_none() {
            match crate::metalfx::Scaler::new(metal, d, &job.images, input, output) {
                Ok(made) => *scaler = Some(made),
                Err(e) => failed = Some(e),
            }
        }
        if let Some(scaler) = scaler {
            if let Err(e) = scaler.encode(metal, d, job, wait, signal) {
                failed = Some(e);
            }
        }
        if let Some(e) = failed {
            eprintln!("[render] Apple MetalFX: {e}: drawn without it from the next picture");
            metal.signal_from_host(d, wait, signal);
            self.failed = true;
        }
    }

    /// How much finer textures are sampled for the picture shown, in mip levels (negative): as
    /// fine as for the window's own size (XeSS's guide: -1 at twice the size), and with FSR and
    /// DLSS a level finer still. FSR's guide gives `log2(render / display) - 1`; NVIDIA's
    /// Streamline sample uses the same, "the formula of the DLSS programming guide".
    /// None while no kit is at work (a size it cannot take, a kit that failed, the stretch):
    /// the picture is only stretched then, and finer textures would shimmer in it.
    pub(crate) fn lod_bias(&self) -> f32 {
        if !self.uses_kit() {
            return 0.0;
        }
        let more = if matches!(self.backend, Backend::Fsr(_) | Backend::OwnFsr | Backend::Dlss(_)) { 1.0 } else { 0.0 };
        -self.ratio.log2() - more
    }

    fn uses_kit(&self) -> bool {
        self.active && !self.failed
    }

    /// A kit is at work on this picture that keeps the card busier than the render thread (see
    /// [`Backend::holds_the_card`]); not while its picture is only stretched, nor for one moved
    /// between two of the kit's, which costs the card next to nothing.
    pub(crate) fn holds_the_card(&self) -> bool {
        self.uses_kit() && self.whole && self.backend.holds_the_card()
    }

    /// Decides, as a picture's drawing starts, whether it goes through the kit. A kit's work takes
    /// as long as drawing the scene at the window's own size, or longer (on a Radeon RX 7900 XT at
    /// 3424x1346: FSR 0.64 ms, XeSS 1.35 ms, the game with 4x MSAA 1.03 ms), and the pictures
    /// between two game frames come several times as often as the screen shows one. So the kit
    /// makes one and a half for each of the screen's `refresh_rate`, and the others are the last of
    /// those moved to where things are now (`crate::moved`). `may`: not where a picture has to go
    /// through the kit (the window has not asked for this, or the pictures before are to be
    /// forgotten). DLSS too: making every one, with Ray Reconstruction above all, it cost more
    /// than the game drawn at the window's own size.
    ///
    /// `least` is the least time between two of the kit's as well: where the scene is path traced, only
    /// its pictures are, and a picture traced takes several times as long as one moved on.
    pub(crate) fn plan(&mut self, may: bool, refresh_rate: Option<u32>, least: std::time::Duration) {
        self.planned = self.planned.wrapping_add(1);
        self.may = may;
        self.whole = match self.every {
            _ if !may || self.reset || !self.uses_kit() || self.engine_sizes.is_none() || self.kept_for.is_none() => true,
            Some(every) => self.planned % every == 0,
            None => self.last.is_none_or(|last| last.elapsed() >= kit_interval(refresh_rate).max(least)),
        };
    }

    /// Pictures may be made between the kit's while frames are dumped (the development aid's).
    pub(crate) fn plans_dumps(&self) -> bool {
        self.every.is_some()
    }

    /// Pictures may be made between the kit's at all, as it stands.
    pub(crate) fn can_go_between(&self) -> bool {
        self.uses_kit()
    }

    /// This picture was drawn to go between two of the kit's, and can.
    pub(crate) fn goes_between(&self) -> bool {
        !self.whole && !self.reset && self.uses_kit() && self.output.is_some() && self.kept_for.is_some()
    }

    /// Whether the kit can denoise the path tracer's light as it upscales (DLSS Ray
    /// Reconstruction): the picture is then traced without the game's own denoiser, and given
    /// with its guides ([`Job::guides`]).
    pub(crate) fn denoises(&self) -> bool {
        matches!(&self.backend, Backend::Dlss(dlss) if dlss.has_ray_reconstruction()) && self.uses_kit() && !self.denoise_failed
    }

    /// This picture's jitter: none unless a kit is at work on it, as only a kit gathers it back up.
    pub(crate) fn jitter(&self) -> [f32; 2] {
        if self.whole && self.uses_kit() { jitter(self.index, phases(self.ratio)) } else { [0.0; 2] }
    }

    /// The output image, if one has been made.
    pub(crate) fn output(&self) -> Option<&Image> {
        self.output.as_ref()
    }

    /// The image of the pictures between the kit's, if one has been made.
    pub(crate) fn moved(&self) -> Option<&Image> {
        self.moved.as_ref()
    }

    /// Whether the output and [`Upscale::moved`] are both made, `extent` in size and of one format.
    pub(crate) fn pictures_fit(&self, extent: vk::Extent2D) -> bool {
        match (&self.output, &self.moved) {
            (Some(output), Some(moved)) => output.extent == extent && moved.extent == extent && output.format == moved.format,
            _ => false,
        }
    }

    /// Makes what a picture between two of the kit's needs, where it is missing or of another
    /// size or format.
    pub(crate) fn fit_between(&mut self, gpu: &Gpu, alloc: &mut Allocator, garbage: &mut Vec<Image>) -> Result<(), String> {
        let Some(output) = &self.output else { return Err("no picture to move on".into()) };
        if self.between.as_ref().is_none_or(|pass| pass.format != output.format) {
            if let Some(old) = self.between.take() {
                let _ = gpu.wait_idle();
                old.destroy(&gpu.device);
            }
            self.between = Some(MovedPass::new(&gpu.device, gpu.pipeline_cache(), output.format)?);
        }
        self.fit_moved(gpu, alloc, garbage)
    }

    /// Makes the image of [`Upscale::moved`], where it is missing or of another size or format
    /// than the output: it is also what the interface is drawn over (see `Split`), for a
    /// picture the kit made, which is copied into it first.
    pub(crate) fn fit_moved(&mut self, gpu: &Gpu, alloc: &mut Allocator, garbage: &mut Vec<Image>) -> Result<(), String> {
        use vk::ImageUsageFlags as U;
        let Some(output) = &self.output else { return Err("no picture to move on".into()) };
        if self.moved.as_ref().is_none_or(|m| m.extent != output.extent || m.format != output.format) {
            let usage = U::COLOR_ATTACHMENT | U::TRANSFER_SRC | U::TRANSFER_DST | U::SAMPLED;
            let made = gpu.create_image(alloc, output.format, output.extent, 1, usage, vk::ImageAspectFlags::COLOR)?;
            garbage.extend(self.moved.replace(made));
        }
        Ok(())
    }

    /// Keeps the depth of the picture the kit was just given (`drawn` of it, from the corner), its
    /// colour and its mask, where pictures may be made between it and the next: see
    /// [`crate::moved`]. `depth` and `mask` are taken and left as the render target's.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn keep_depth(&mut self, gpu: &Gpu, alloc: &mut Allocator, cmd: vk::CommandBuffer, picture: &Image, depth: &Image, mask: &Image, drawn: vk::Extent2D, garbage: &mut Vec<Image>) {
        use vk::ImageUsageFlags as U;
        self.kept_for = None;
        if !self.may || !self.uses_kit() {
            return;
        }
        let aspect = vk::ImageAspectFlags::DEPTH;
        if self.kept_depth.as_ref().is_none_or(|k| k.extent != depth.extent || k.format != depth.format) {
            match gpu.create_image(alloc, depth.format, depth.extent, 1, U::TRANSFER_DST | U::SAMPLED, aspect) {
                Ok(made) => garbage.extend(self.kept_depth.replace(made)),
                // (Every picture goes through the kit then.)
                Err(_) => return,
            }
        }
        let color = vk::ImageAspectFlags::COLOR;
        if self.kept_color.as_ref().is_none_or(|k| k.extent != picture.extent || k.format != picture.format) {
            match gpu.create_image(alloc, picture.format, picture.extent, 1, U::TRANSFER_DST | U::SAMPLED, color) {
                Ok(made) => garbage.extend(self.kept_color.replace(made)),
                Err(_) => return,
            }
        }
        if self.kept_mask.as_ref().is_none_or(|k| k.extent != mask.extent || k.format != mask.format) {
            match gpu.create_image(alloc, mask.format, mask.extent, 1, U::TRANSFER_DST | U::SAMPLED, color) {
                Ok(made) => garbage.extend(self.kept_mask.replace(made)),
                Err(_) => return,
            }
        }
        let (Some(kept), Some(kept_color), Some(kept_mask)) = (&self.kept_depth, &self.kept_color, &self.kept_mask) else { return };
        let written = (vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_WRITE);
        let before = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE);
        let read = (vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::PipelineStageFlags2::FRAGMENT_SHADER, vk::AccessFlags2::SHADER_READ);
        let layers = vk::ImageSubresourceLayers::default().aspect_mask(aspect).layer_count(1);
        let region = vk::ImageCopy::default().src_subresource(layers).dst_subresource(layers).extent(vk::Extent3D { width: drawn.width, height: drawn.height, depth: 1 });
        let color_layers = vk::ImageSubresourceLayers::default().aspect_mask(color).layer_count(1);
        let color_region = region.src_subresource(color_layers).dst_subresource(color_layers);
        // (The picture is left by `record` ready to be copied from.)
        barriers(
            &gpu.device,
            cmd,
            &[
                (depth.image, aspect, DEPTH_ATTACHMENT, SRC_READ),
                (mask.image, color, ATTACHMENT, SRC_READ),
                (kept.image, aspect, before, written),
                (kept_color.image, color, before, written),
                (kept_mask.image, color, before, written),
            ],
        );
        unsafe {
            gpu.device.cmd_copy_image(cmd, depth.image, SRC_READ.0, kept.image, written.0, &[region]);
            gpu.device.cmd_copy_image(cmd, picture.image, SRC_READ.0, kept_color.image, written.0, &[color_region]);
            gpu.device.cmd_copy_image(cmd, mask.image, SRC_READ.0, kept_mask.image, written.0, &[color_region]);
        }
        barriers(
            &gpu.device,
            cmd,
            &[
                (depth.image, aspect, SRC_READ, DEPTH_ATTACHMENT),
                (mask.image, color, SRC_READ, ATTACHMENT),
                (kept.image, aspect, written, read),
                (kept_color.image, color, written, read),
                (kept_mask.image, color, written, read),
            ],
        );
        self.kept_for = Some(drawn);
    }

    /// Records a picture between two of the kit's: the last of those moved to where `motion` says
    /// things are in `picture` now, into [`Upscale::moved`], which is left ready to be copied from.
    /// The images are taken and left as by [`Upscale::record`]; `signal` and `relit`, see
    /// [`crate::moved`]. Called outside a render pass, after [`Upscale::fit_between`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_between(&self, gpu: &Gpu, cmd: vk::CommandBuffer, picture: &Image, depth: &Image, motion: &MotionTargets, drawn: vk::Extent2D, signal: f32, camera: Camera, relit: bool) {
        let (Some(pass), Some(last), Some(moved), Some(last_depth), Some(last_picture), Some(last_mask)) =
            (&self.between, &self.output, &self.moved, &self.kept_depth, &self.kept_color, &self.kept_mask)
        else {
            return;
        };
        let color = vk::ImageAspectFlags::COLOR;
        let read = (vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::PipelineStageFlags2::FRAGMENT_SHADER, vk::AccessFlags2::SHADER_READ);
        let written = (vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags2::COLOR_ATTACHMENT_WRITE);
        // (The picture moved on before may still be on its way to the window.)
        let before = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE);
        let held = [
            (picture, color, SRC_READ),
            (depth, vk::ImageAspectFlags::DEPTH, DEPTH_ATTACHMENT),
            (&motion.motion, color, ATTACHMENT),
            (&motion.reactive, color, ATTACHMENT),
            (last, color, SRC_READ),
        ];
        let [a, b, c, e, g] = held.map(|(image, aspect, held)| (image.image, aspect, held, read));
        barriers(&gpu.device, cmd, &[a, b, c, e, g, (moved.image, color, before, written)]);
        pass.record(gpu, cmd, &moved::Inputs { picture, depth, motion: &motion.motion, mask: &motion.reactive, last, last_depth, last_picture, last_mask, drawn, signal, camera, relit }, moved);
        let [a, b, c, e, g] = held.map(|(image, aspect, held)| (image.image, aspect, read, held));
        barriers(&gpu.device, cmd, &[a, b, c, e, g, (moved.image, color, written, SRC_READ)]);
    }

    /// Which of the inputs (colour, depth, motion vectors, mask) are copied out of the render
    /// target: none to be stretched, and for the kits none either, as they read the render
    /// target's own images, where the picture starts at their corner, as the game's does, and
    /// take the size drawn within them. A format that is not the kit's is converted, which is a
    /// copy: a colour format, and DLSS's mask (see [`Backend::mask_format`]). The development
    /// aids take copies. (DLSS had copies of all four, a full set of copies and barriers a
    /// picture that FSR and XeSS had done without.)
    /// MetalFX always takes copies: given the render target's own images, larger than the picture,
    /// it drew blocks of black and noise into the top left of some pictures (in Kachikochi Lava,
    /// the same ones each time), and none with copies the picture's size.
    fn copied(&self, color_format: vk::Format, src: vk::Rect2D) -> [bool; 4] {
        let kit = self.uses_kit();
        let all = self.dumps_motion || kit && (src.offset != vk::Offset2D::default() || matches!(self.backend, Backend::MetalFx));
        let mask = all || kit && self.backend.mask_format() != REACTIVE_FORMAT;
        [all || self.in_format(color_format) != color_format, all, all, mask]
    }

    /// The format an upscaler takes the picture drawn in: a kit's own (see [`kit_format`]), but
    /// the render target's as it is for the game's own FSR passes, which read any format a
    /// shader reads. (Given 16-bit floats like the kits, they had a copy of every HDR picture
    /// made for them, the size it is drawn at, that told them nothing new.)
    fn in_format(&self, color_format: vk::Format) -> vk::Format {
        if self.uses_kit() && !matches!(self.backend, Backend::OwnFsr) { kit_format(color_format) } else { color_format }
    }

    /// A picture was stretched as the window's size was too new for a kit to be made for it: the
    /// next may be upscaled, also where nothing else asks for one.
    pub(crate) fn waits(&self) -> bool {
        !matches!(self.backend, Backend::Stretch) && !self.failed && self.waits
    }

    /// The picture is drawn again for [`Upscale::waits`]: if it does not come as far as the
    /// upscaler (the display went away, the window has no size now), nothing waits any more.
    pub(crate) fn tried_again(&mut self) {
        self.waits = false;
    }

    /// Whether a kit not made for `sizes` is to be made for them now. While a window is dragged
    /// to another size, every picture has a size of its own, and making a kit's upscaler takes
    /// as long as many pictures: they are stretched until a size has stayed for a moment.
    fn settled(&mut self, sizes: (vk::Extent2D, vk::Extent2D)) -> bool {
        if self.asked.is_none_or(|(asked, _)| asked != sizes) {
            self.asked = Some((sizes, self.asked.map(|_| std::time::Instant::now())));
        }
        let since = self.asked.and_then(|(_, since)| since);
        self.engine_sizes == Some(sizes) || since.is_none_or(|since| since.elapsed() >= SETTLES)
    }

    /// Makes the images for `job` where they are missing or of another size; the old ones go in
    /// `garbage`, to be let go once the frames that use them are done.
    pub(crate) fn fit(&mut self, gpu: &Gpu, alloc: &mut Allocator, color_format: vk::Format, job: &Job, garbage: &mut Vec<Image>) -> Result<(), String> {
        use vk::ImageUsageFlags as U;
        let size = job.src.extent;
        self.kit_input = kit_input(size, job.output);
        let sizes = (self.kit_input, job.output);
        // (A window smaller than the least the game is drawn at shows the whole picture made
        // smaller, which no kit does. A pixel over, from rounding, is left out instead.)
        let larger = size.width > job.output.width + 1 || size.height > job.output.height + 1;
        let settled = self.settled(sizes);
        self.waits = !settled;
        self.active = !matches!(self.backend, Backend::Stretch) && !larger && settled && self.unfit != Some(sizes);
        let kit = self.uses_kit();
        let hdr = job.signal < 1.0 && !self.linear_failed;
        if job.guides.is_some() && self.sky_albedo.is_none() {
            // (Without it, the sky is given as before: white, all of its colour light.)
            match SkyAlbedoPass::new(&gpu.device, gpu.pipeline_cache()) {
                Ok(pass) => self.sky_albedo = Some(pass),
                Err(e) => eprintln!("[render] DLSS Ray Reconstruction's sky albedo: {e}"),
            }
        }
        let in_format = self.in_format(color_format);
        let mask_format = if kit { self.backend.mask_format() } else { REACTIVE_FORMAT };
        let mut remade = false;
        let copied = self.copied(color_format, job.src);
        let wanted = [
            (in_format, vk::ImageAspectFlags::COLOR),
            (crate::renderer::DEPTH_FORMAT, vk::ImageAspectFlags::DEPTH),
            (MOTION_FORMAT, vk::ImageAspectFlags::COLOR),
            (mask_format, vk::ImageAspectFlags::COLOR),
        ];
        let as_wanted = |i: usize| match &self.inputs[i] {
            Some(image) => copied[i] && image.extent == size && image.format == wanted[i].0,
            None => !copied[i],
        };
        if !(0..4).all(as_wanted) {
            let mut made = [None, None, None, None];
            for (i, (format, aspect)) in wanted.into_iter().enumerate().filter(|&(i, _)| copied[i]) {
                match gpu.create_image(alloc, format, size, 1, INPUT_USAGE, aspect) {
                    Ok(image) => made[i] = Some(image),
                    Err(e) => {
                        for image in made.iter().flatten() {
                            gpu.destroy_image(alloc, image);
                        }
                        return Err(e);
                    }
                }
            }
            garbage.extend(std::mem::replace(&mut self.inputs, made).into_iter().flatten());
            self.reset = true;
            remade = true;
        }
        if kit && self.engine_sizes != Some(sizes) {
            self.reset = true;
            remade = true;
        }
        // A kit writes its picture from compute shaders: into the output where the format is
        // the kit's, else into an image of its own, copied over.
        // (MetalFX writes the picture's own format: what it writes is shown as it is, as the
        // picture's commands after it run apart from those before.)
        let out_format = if matches!(self.backend, Backend::MetalFx) { color_format } else { kit_format(color_format) };
        // (Asked for on a card that has none, FSR 4 is FSR 3.1: known before anything is made for it, or
        // all of it was made twice, a second and more at the start.)
        if kit && let Some(warming) = &mut self.warming {
            warming.settle();
        }
        // (FSR 4's goes into an image of its own always: the steadying pass reads it, and what that
        // makes is copied over.)
        let steadied = kit && self.backend.network() && !self.steady_failed;
        let direct = !kit || (out_format == color_format && !steadied);
        if self.output.as_ref().is_none_or(|o| o.extent != job.output || o.format != color_format)
            // (One there is already is kept where it is not needed any more, as FSR 3.1 has taken the place
            // of an FSR 4 that did not start at this size: made anew, so was the upscaler.)
            || (kit && !direct && self.kit_output.is_none())
        {
            // (Also while the picture is only stretched: a kit may take over at this size.)
            let written_by_a_kit = !matches!(self.backend, Backend::Stretch) && out_format == color_format && !steadied;
            let storage = if written_by_a_kit && gpu.format_has(color_format, vk::FormatFeatureFlags::STORAGE_IMAGE) { U::STORAGE } else { U::empty() };
            if kit && direct && !gpu.format_has(color_format, vk::FormatFeatureFlags::STORAGE_IMAGE) {
                return Err(format!("this graphics card cannot write {color_format:?} pictures from compute shaders"));
            }
            let usage = U::TRANSFER_DST | U::TRANSFER_SRC | U::SAMPLED | storage;
            let output = gpu.create_image(alloc, color_format, job.output, 1, usage, vk::ImageAspectFlags::COLOR)?;
            // Both made before either replaces the old, so a failure leaves the old pair.
            let kit_output = if direct {
                None
            } else {
                let usage = KIT_OUTPUT_USAGE;
                match gpu.create_image(alloc, out_format, job.output, 1, usage, vk::ImageAspectFlags::COLOR) {
                    Ok(image) => Some(image),
                    Err(e) => {
                        gpu.destroy_image(alloc, &output);
                        return Err(e);
                    }
                }
            };
            garbage.extend(self.output.replace(output));
            garbage.extend(std::mem::replace(&mut self.kit_output, kit_output));
            self.reset = true;
            remade = true;
        }
        if kit && self.backend.takes_exposure() && self.exposure.is_none() {
            let usage = EXPOSURE_USAGE;
            let one = vk::Extent2D { width: 1, height: 1 };
            self.exposure = Some(gpu.create_image(alloc, vk::Format::R32_SFLOAT, one, 1, usage, vk::ImageAspectFlags::COLOR)?);
            self.exposure_set.set(false);
        }
        // (Ray Reconstruction where it is wanted, also for a first picture at a new size that
        // was traced for the game's own denoiser, as the kit was not yet at work for it: that one
        // is stretched, and the kit is not made twice, as DLSS's upscaler and then again.)
        let reconstructs = matches!(&self.backend, Backend::Dlss(dlss) if dlss.has_ray_reconstruction());
        let denoise = (job.guides.is_some() || self.wants_denoise && reconstructs) && !self.denoise_failed;
        if kit && (remade || self.engine.is_none() || denoise != self.denoising) {
            let mut started = self.start_engine(gpu, alloc, self.kit_input, job.output, denoise, hdr);
            if let (true, Err(e)) = (denoise, &started) {
                // DLSS's upscaler instead, and the game's own denoiser from the next picture.
                eprintln!("[render] DLSS Ray Reconstruction: {e}: the game's own denoiser instead");
                self.denoise_failed = true;
                started = self.start_engine(gpu, alloc, self.kit_input, job.output, false, hdr);
            }
            self.denoising = denoise && started.is_ok() && !self.denoise_failed;
            if let Err(e) = started {
                eprintln!("[render] {}: {e}: stretched at this size", self.backend.label());
                self.unfit = Some(sizes);
                self.active = false;
                self.stop_engine(gpu, alloc);
                return Ok(());
            }
            self.engine_sizes = Some(sizes);
        }
        if steadied && self.backend.network() {
            let made = match &mut self.steady {
                Some(steady) => steady.fit(gpu, alloc, job.output, garbage),
                None => Steady::new(&gpu.device, gpu.pipeline_cache()).and_then(|steady| self.steady.insert(steady).fit(gpu, alloc, job.output, garbage)),
            };
            if let Err(e) = made {
                eprintln!("[render] {e}: FSR 4's picture is shown as it is");
                self.steady_failed = true;
            }
        }
        // FSR 4 on an HDR picture is given linear light: an image of the size it takes, made with
        // the passes that fill it and bring its picture back.
        let mut linear = kit && matches!(&self.engine, Some(Engine::Fsr(context)) if context.linear);
        if linear && self.linear_pass.is_none() {
            match LinearPass::new(&gpu.device, gpu.pipeline_cache()) {
                Ok(pass) => self.linear_pass = Some(pass),
                Err(e) => {
                    // (Made again for the picture as the game has it, which it takes too.)
                    eprintln!("[render] FSR 4's linear light pass: {e}: FSR 4 is given the picture's own colours");
                    (self.linear_failed, linear) = (true, false);
                    if let Err(e) = self.start_engine(gpu, alloc, self.kit_input, job.output, false, false) {
                        eprintln!("[render] {}: {e}: stretched at this size", self.backend.label());
                        self.unfit = Some(sizes);
                        self.active = false;
                        self.stop_engine(gpu, alloc);
                        return Ok(());
                    }
                    self.engine_sizes = Some(sizes);
                }
            }
        }
        let size = self.kit_input;
        if !linear || self.linear.as_ref().is_some_and(|image| image.extent != size) {
            garbage.extend(self.linear.take());
        }
        if linear && self.linear.is_none() {
            self.linear = Some(gpu.create_image(alloc, vk::Format::R16G16B16A16_SFLOAT, size, 1, U::STORAGE | U::SAMPLED, vk::ImageAspectFlags::COLOR)?);
        }
        Ok(())
    }

    /// Makes (or readies again) the kit's upscaler for pictures drawn at `input` and shown at
    /// `output`, denoising them too where `denoise` (DLSS's only).
    fn start_engine(&mut self, gpu: &Gpu, alloc: &mut Allocator, input: vk::Extent2D, output: vk::Extent2D, denoise: bool, hdr: bool) -> Result<(), String> {
        let physical = gpu.physical;
        let device = gpu.device.handle();
        let started = std::time::Instant::now();
        // FSR's is made for its sizes: made again.
        if matches!(self.backend, Backend::Fsr(_) | Backend::OwnFsr) {
            self.stop_engine(gpu, alloc);
        }
        let made = match &self.backend {
            Backend::Stretch => Ok(()),
            Backend::OwnFsr => {
                // The format it writes: the output's, or the kit's output image's.
                let format = self.kit_output.as_ref().or(self.output.as_ref()).map(|image| image.format).ok_or("no picture to write")?;
                if self.own.as_ref().is_some_and(|passes| passes.format != format) {
                    if let Some(mut old) = self.own.take() {
                        old.destroy(&gpu.device);
                    }
                }
                if self.own.is_none() {
                    self.own = Some(fsr3::Passes::new(gpu, format)?);
                }
                self.engine = Some(Engine::Own(fsr3::Context::new(gpu, alloc, input, output)?));
                Ok(())
            }
            Backend::Fsr(ffx) => {
                // The one made ahead, if it is for these sizes (else let go of).
                let ahead = self.warming.take().filter(|warming| warming.sizes == (input, output) && warming.hdr == hdr).and_then(|mut warming| warming.context());
                let context = match ahead {
                    Some(context) => context,
                    None => ffx.upscaler(&gpu.instance, device, physical, input, output, self.debug, hdr)?,
                };
                self.engine = Some(Engine::Fsr(context));
                Ok(())
            }
            Backend::Xess(xess) => {
                if self.engine.is_none() {
                    self.engine = Some(Engine::Xess(xess.context(gpu.instance.handle(), physical, device)?));
                } else {
                    // Readied again only with the GPU done with its work.
                    gpu.wait_idle().map_err(|e| format!("wait for the GPU: {e}"))?;
                }
                let Some(Engine::Xess(context)) = &mut self.engine else { unreachable!("an XeSS upscaler") };
                xess.fit(context, input, output, gpu.pipeline_cache())
            }
            #[cfg(target_os = "macos")]
            Backend::MetalFx => {
                // (The Metal side is kept; the scaler is made again for the new sizes.)
                let metal = match self.engine.take() {
                    Some(Engine::MetalFx(metal, _)) => metal,
                    _ => crate::metalfx::Metal::new(gpu)?,
                };
                self.engine = Some(Engine::MetalFx(metal, None));
                Ok(())
            }
            #[cfg(not(target_os = "macos"))]
            Backend::MetalFx => Err("MetalFX is part of macOS".into()),
            Backend::Dlss(dlss) => {
                match &mut self.engine {
                    None => self.engine = Some(Engine::Dlss(dlss.context())),
                    // DLSS made for other sizes is let go of, with the GPU done with it, and made
                    // again for these at its next picture.
                    Some(Engine::Dlss(context)) => {
                        gpu.wait_idle().map_err(|e| format!("wait for the GPU: {e}"))?;
                        dlss.free(context);
                    }
                    Some(_) => unreachable!("a DLSS upscaler"),
                }
                let Some(Engine::Dlss(context)) = &mut self.engine else { unreachable!("a DLSS upscaler") };
                dlss.fit(context, input, output, denoise)
            }
        };
        if made.is_ok() {
            eprintln!("[render] {} ready in {} ms", self.backend.label(), started.elapsed().as_millis());
            sb4_perf::milestone("upscaler ready");
        }
        made
    }

    /// Waits for the upscaler that is being made ahead, if one is, and lets go of it: the program
    /// ends before the first picture used it.
    pub(crate) fn let_go_of_warming(&mut self) {
        self.warming = None;
    }

    /// Lets go of the kit's upscaler, once the GPU is done with it.
    fn stop_engine(&mut self, gpu: &Gpu, alloc: &mut Allocator) {
        self.engine_sizes = None;
        let Some(engine) = self.engine.take() else { return };
        let _ = gpu.wait_idle();
        match (engine, &self.backend) {
            (Engine::Fsr(context), Backend::Fsr(ffx)) => ffx.destroy(context),
            (Engine::Own(context), Backend::OwnFsr) => context.destroy(gpu, alloc),
            (Engine::Xess(context), Backend::Xess(xess)) => xess.destroy(context),
            (Engine::Dlss(mut context), Backend::Dlss(dlss)) => dlss.free(&mut context),
            #[cfg(target_os = "macos")]
            (Engine::MetalFx(metal, _), _) => metal.destroy(&gpu.device),
            _ => {}
        }
    }

    /// Records the upscaling of `job`: the region of `picture` (ready to be copied from, and
    /// left so), `depth` (a depth attachment, and left one) and `motion` (colour attachments,
    /// and left so) copied into the inputs, or read as they are (see [`Upscale::copied`]), and the
    /// upscaler run into the output, which is left ready to be copied from. Called outside a
    /// render pass, after [`Upscale::fit`]. Once the kit has run, `then` is given the depth and
    /// motion vectors it read (copies, or the render target's own: ready to be read in shaders,
    /// from their top left) and the size drawn, for frame generation; not where it did not run.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &mut self,
        gpu: &Gpu,
        cmd: vk::CommandBuffer,
        picture: &Image,
        depth: &Image,
        motion: &MotionTargets,
        job: &Job,
        then: &mut dyn FnMut(ffx::Image, ffx::Image, vk::Extent2D),
    ) {
        let Some(output) = &self.output else { return };
        let d = &gpu.device;
        let color = vk::ImageAspectFlags::COLOR;
        let depth_aspect = vk::ImageAspectFlags::DEPTH;
        // What was in the inputs and the output is not kept, but the frame before may still be
        // reading them (copies, the kit's passes, the blit, the present pass): written only after that.
        let none = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::from_raw(vk::PipelineStageFlags2::ALL_TRANSFER.as_raw() | vk::PipelineStageFlags2::COMPUTE_SHADER.as_raw()), vk::AccessFlags2::NONE);
        let shown = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE);
        let src_read = SRC_READ;
        let dst_write = (vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_WRITE);
        let (attachment, depth_attachment) = (ATTACHMENT, DEPTH_ATTACHMENT);
        // Each input: the render target's image, its aspect, how that is now and is to be left,
        // and the copy the kit is given of it, if any.
        let targets = [
            (picture, color, src_read, &self.inputs[0]),
            (depth, depth_aspect, depth_attachment, &self.inputs[1]),
            (&motion.motion, color, attachment, &self.inputs[2]),
            (&motion.reactive, color, attachment, &self.inputs[3]),
        ];
        // The render target's images, to be copied from, and the copies, to be copied into.
        let mut before = Vec::with_capacity(8);
        for (target, aspect, held, copy) in targets {
            let Some(copy) = copy else { continue };
            if held != src_read {
                before.push((target.image, aspect, held, src_read));
            }
            before.push((copy.image, aspect, none, dst_write));
        }
        if !before.is_empty() {
            barriers(d, cmd, &before);
        }
        let region = |aspect| {
            let layers = vk::ImageSubresourceLayers::default().aspect_mask(aspect).layer_count(1);
            vk::ImageCopy::default()
                .src_subresource(layers)
                .src_offset(vk::Offset3D { x: job.src.offset.x, y: job.src.offset.y, z: 0 })
                .dst_subresource(layers)
                .extent(vk::Extent3D { width: job.src.extent.width, height: job.src.extent.height, depth: 1 })
        };
        // A colour image copied over, or where the kit takes another format, converted into it.
        let copy = |from: vk::Image, from_format: vk::Format, to: &Image| unsafe {
            if to.format == from_format {
                d.cmd_copy_image(cmd, from, src_read.0, to.image, dst_write.0, &[region(color)]);
            } else {
                let layers = vk::ImageSubresourceLayers::default().aspect_mask(color).layer_count(1);
                let (x, y) = (job.src.offset.x, job.src.offset.y);
                let (w, h) = (job.src.extent.width as i32, job.src.extent.height as i32);
                let blit = vk::ImageBlit::default()
                    .src_subresource(layers)
                    .src_offsets([vk::Offset3D { x, y, z: 0 }, vk::Offset3D { x: x + w, y: y + h, z: 1 }])
                    .dst_subresource(layers)
                    .dst_offsets([vk::Offset3D::default(), vk::Offset3D { x: w, y: h, z: 1 }]);
                d.cmd_blit_image(cmd, from, src_read.0, to.image, dst_write.0, &[blit], vk::Filter::NEAREST);
            }
        };
        let mut after = Vec::with_capacity(4);
        for (target, aspect, held, into) in targets {
            let Some(into) = into else { continue };
            if aspect == depth_aspect {
                unsafe { d.cmd_copy_image(cmd, target.image, src_read.0, into.image, dst_write.0, &[region(depth_aspect)]) };
            } else {
                copy(target.image, target.format, into);
            }
            if held != src_read {
                after.push((target.image, aspect, src_read, held));
            }
        }
        if !after.is_empty() {
            barriers(d, cmd, &after);
        }
        // What the kit reads: the copies, as they were just written, and the render target's own.
        let given = targets.map(|(target, aspect, held, copy)| match copy {
            Some(copy) => Given { image: copy, aspect, held: dst_write },
            None => Given { image: target, aspect, held },
        });
        let layers = vk::ImageSubresourceLayers::default().aspect_mask(color).layer_count(1);
        let corner = |e: vk::Extent2D| vk::Offset3D { x: e.width as i32, y: e.height as i32, z: 1 };
        let stretch = |from: &Image, from_at: vk::Offset2D, from_size: vk::Extent2D, filter: vk::Filter| {
            barrier(d, cmd, output.image, color, shown, dst_write);
            let start = vk::Offset3D { x: from_at.x, y: from_at.y, z: 0 };
            let end = corner(from_size);
            let blit = vk::ImageBlit::default()
                .src_subresource(layers)
                .src_offsets([start, vk::Offset3D { x: start.x + end.x, y: start.y + end.y, z: 1 }])
                .dst_subresource(layers)
                .dst_offsets([vk::Offset3D::default(), corner(job.output)]);
            unsafe { d.cmd_blit_image(cmd, from.image, src_read.0, output.image, dst_write.0, &[blit], filter) };
            barrier(d, cmd, output.image, color, dst_write, src_read);
        };
        let ready = self.uses_kit() && !(self.denoising && job.guides.is_none());
        let ran = if ready { self.run_kit(gpu, cmd, &given, output, job, shown) } else { Err(String::new()) };
        match ran {
            Ok(()) => {
                // Frame generation reads what the kit read, as the kit left it.
                let image = |i: &Image| ffx::Image { image: i.image, format: i.format, extent: i.extent };
                then(image(given[1].image), image(given[2].image), self.kit_input);
                // The render target's own images as they were; the copies of the motion vectors
                // and mask ready to be copied from, for `motion_inputs`.
                let made = self.kit_output.as_ref().unwrap_or(output);
                let network = self.backend.network() && !self.steady_failed;
                let steadied = match (&mut self.steady, &self.kit_output) {
                    (Some(steady), Some(kit_output)) if network => {
                        let read = (vk::ImageLayout::GENERAL, vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_READ);
                        barrier(d, cmd, kit_output.image, color, Self::KIT_WRITE, read);
                        // (The kit is given the region drawn from its corner on, copied where it is not there.)
                        let drawn = Drawn { motion: given[2].image, mask: given[3].image, at: vk::Offset2D::default(), size: self.kit_input };
                        steady.record(gpu, cmd, kit_output, &drawn, 1.0 / job.signal, job.reset)
                    }
                    _ => None,
                };
                let mut after = vec![(made.image, color, Self::KIT_WRITE, src_read)];
                for (n, (_, aspect, held, copy)) in targets.iter().enumerate() {
                    match copy {
                        None => after.push((given[n].image.image, *aspect, Self::KIT_READ, *held)),
                        Some(copy) if n >= 2 => after.push((copy.image, color, Self::KIT_READ, src_read)),
                        Some(_) => {}
                    }
                }
                barriers(d, cmd, &after);
                if let Some(kit_output) = steadied.or(self.kit_output.as_ref()) {
                    // Into the output's format, at its size.
                    stretch(kit_output, vk::Offset2D::default(), job.output, vk::Filter::NEAREST);
                }
            }
            Err(e) => {
                if let Some(steady) = &mut self.steady {
                    steady.forget();
                }
                if !e.is_empty() && self.denoising {
                    // DLSS's upscaler from the next picture, with the game's own denoiser.
                    eprintln!("[render] DLSS Ray Reconstruction: {e}: stretched this once, the game's own denoiser from now on");
                    self.denoise_failed = true;
                } else if !e.is_empty() {
                    eprintln!("[render] {}: {e}: stretched instead", self.backend.label());
                    self.failed = true;
                }
                // The inputs as the copies left them, or as the render target has them.
                match &self.inputs[0] {
                    Some(copy) => {
                        barrier(d, cmd, copy.image, color, dst_write, src_read);
                        stretch(copy, vk::Offset2D::default(), job.src.extent, vk::Filter::LINEAR);
                    }
                    None => stretch(picture, job.src.offset, job.src.extent, vk::Filter::LINEAR),
                }
                for copy in self.inputs[2..].iter().flatten() {
                    barrier(d, cmd, copy.image, color, dst_write, src_read);
                }
            }
        }
        self.index = self.index.wrapping_add(1);
        self.reset = false;
    }

    /// How the kits read their inputs: sampled in compute shaders.
    const KIT_READ: (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2) =
        (vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_READ);
    /// How the kits write their picture: from compute shaders (and whatever else they record).
    const KIT_WRITE: (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2) = (
        vk::ImageLayout::GENERAL,
        vk::PipelineStageFlags2::ALL_COMMANDS,
        vk::AccessFlags2::from_raw(vk::AccessFlags2::SHADER_READ.as_raw() | vk::AccessFlags2::SHADER_WRITE.as_raw()),
    );

    /// Records the kit's work: the inputs (copies just written, or the render target's own) made
    /// ready to be read, the kit's picture to be written, and the kit run. On an error nothing was
    /// recorded but the barriers, the inputs left as they were.
    fn run_kit(
        &self,
        gpu: &Gpu,
        cmd: vk::CommandBuffer,
        inputs: &[Given; 4],
        output: &Image,
        job: &Job,
        shown: (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2),
    ) -> Result<(), String> {
        let (Some(engine), backend) = (&self.engine, &self.backend) else { return Err("not started".into()) };
        // (Before anything is recorded: the inputs stay as they were.)
        if matches!(engine, Engine::Fsr(context) if context.linear) && (self.linear.is_none() || self.linear_pass.is_none()) {
            return Err("the linear light pass is not made".into());
        }
        let d = &gpu.device;
        let color = vk::ImageAspectFlags::COLOR;
        let [in_color, in_depth, in_motion, in_reactive] = inputs.each_ref().map(|given| given.image);
        let target = self.kit_output.as_ref().unwrap_or(output);
        let [c, d0, m, r] = inputs.each_ref().map(|given| (given.image.image, given.aspect, given.held, Self::KIT_READ));
        barriers(d, cmd, &[c, d0, m, r, (target.image, color, shown, Self::KIT_WRITE)]);
        // The exposure, 1, set once.
        if let (Some(exposure), false) = (&self.exposure, self.exposure_set.get()) {
            let undefined = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::NONE, vk::AccessFlags2::NONE);
            let write = (vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::PipelineStageFlags2::CLEAR, vk::AccessFlags2::TRANSFER_WRITE);
            barrier(d, cmd, exposure.image, color, undefined, write);
            let range = [vk::ImageSubresourceRange::default().aspect_mask(color).level_count(1).layer_count(1)];
            unsafe { d.cmd_clear_color_image(cmd, exposure.image, write.0, &vk::ClearColorValue { float32: [1.0; 4] }, &range) };
            barrier(d, cmd, exposure.image, color, write, Self::KIT_READ);
            self.exposure_set.set(true);
        }
        let ran = match (backend, engine) {
            (Backend::Fsr(ffx), Engine::Fsr(context)) => {
                let image = |i: &Image| ffx::Image { image: i.image, format: i.format, extent: i.extent };
                // FSR 4 on an HDR picture is given it as linear light, made from the signal.
                let converted = match (&self.linear, &self.linear_pass) {
                    (Some(linear), Some(pass)) if context.linear => {
                        let general = (vk::ImageLayout::GENERAL, vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_WRITE);
                        let none = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::NONE);
                        barrier(d, cmd, linear.image, color, none, general);
                        // (The colour starts at the copy's corner, or where the region does.)
                        let at = if self.inputs[0].is_some() { vk::Offset2D::default() } else { job.src.offset };
                        pass.encode(gpu, cmd, in_color, at, linear, self.kit_input);
                        barrier(d, cmd, linear.image, color, general, Self::KIT_READ);
                        Some(linear)
                    }
                    // (Never where it takes linear light: looked at first.)
                    _ => None,
                };
                let frame = ffx::Frame {
                    render: self.kit_input,
                    exposure: self.exposure.as_ref().map(image),
                    color: image(converted.unwrap_or(in_color)),
                    depth: image(in_depth),
                    motion: image(in_motion),
                    reactive: image(in_reactive),
                    output: image(target),
                    jitter: job.jitter,
                    frame_time: job.frame_time,
                    reset: job.reset,
                    camera: job.camera.unwrap_or(SOME_CAMERA),
                };
                let ran = ffx.dispatch(context, cmd, &frame);
                if let (Ok(()), Some(pass), true) = (&ran, &self.linear_pass, converted.is_some()) {
                    pass.decode(gpu, cmd, target, job.output);
                }
                ran
            }
            (Backend::OwnFsr, Engine::Own(context)) => match &self.own {
                Some(passes) => {
                    let frame = fsr3::Frame {
                        color: in_color.view,
                        depth: in_depth.view,
                        motion: in_motion.view,
                        reactive: in_reactive.view,
                        output: target.view,
                        jitter: job.jitter,
                        phases: phases(self.ratio),
                        reset: job.reset,
                        camera: job.camera.unwrap_or(SOME_CAMERA),
                        sharpness: self.rcas,
                    };
                    context.dispatch(passes, d, cmd, &frame);
                    Ok(())
                }
                None => Err("its passes are not made".into()),
            },
            (Backend::Xess(xess), Engine::Xess(context)) => {
                let image = |i: &Image| xess::Image { image: i.image, view: i.view, format: i.format, extent: i.extent };
                let frame = xess::Frame {
                    color: image(in_color),
                    depth: image(in_depth),
                    motion: image(in_motion),
                    reactive: image(in_reactive),
                    output: image(target),
                    jitter: job.jitter,
                    reset: job.reset,
                };
                xess.execute(context, cmd, &frame)
            }
            (Backend::Dlss(dlss), Engine::Dlss(context)) => {
                let image = |i: &Image, usage| dlss::Image { image: i.image, view: i.view, format: i.format, extent: i.extent, usage };
                // (A copy's usage, or the render target's own.)
                let usage = |n: usize, own: vk::ImageUsageFlags| if self.inputs[n].is_some() { INPUT_USAGE } else { own };
                let out_usage = if self.kit_output.is_some() { KIT_OUTPUT_USAGE } else { INPUT_USAGE | vk::ImageUsageFlags::STORAGE };
                let guide = |g: &Guide| dlss::Image { image: g.image, view: g.view, format: g.format, extent: g.extent, usage: GUIDE_USAGE };
                let guides = job.guides.filter(|_| self.denoising);
                if let (Some([albedo, specular_albedo, _]), Some(pass)) = (&guides, &self.sky_albedo) {
                    // The colour starts at the copy's corner, or where the guides' region does.
                    let color_at = if self.inputs[0].is_some() { vk::Offset2D::default() } else { job.src.offset };
                    let size = vk::Extent2D { width: self.kit_input.width.min(job.src.extent.width), height: self.kit_input.height.min(job.src.extent.height) };
                    pass.record(gpu, cmd, in_color, color_at, albedo, specular_albedo, job.src.offset, size, 1.0 / job.signal);
                }
                let guides = guides.map(|[albedo, specular_albedo, normal_roughness]| dlss::Guides {
                    albedo: guide(&albedo),
                    specular_albedo: guide(&specular_albedo),
                    normal_roughness: guide(&normal_roughness),
                    at: job.src.offset,
                });
                let frame = dlss::Frame {
                    color: image(in_color, usage(0, TARGET_USAGE | vk::ImageUsageFlags::COLOR_ATTACHMENT)),
                    depth: image(in_depth, usage(1, TARGET_USAGE | vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT)),
                    motion: image(in_motion, usage(2, TARGET_USAGE | vk::ImageUsageFlags::COLOR_ATTACHMENT)),
                    reactive: image(in_reactive, usage(3, TARGET_USAGE | vk::ImageUsageFlags::COLOR_ATTACHMENT)),
                    exposure: self.exposure.as_ref().map(|e| image(e, EXPOSURE_USAGE)),
                    output: image(target, out_usage),
                    jitter: job.jitter,
                    reset: job.reset,
                    camera: job.camera.unwrap_or(SOME_CAMERA),
                    guides,
                };
                dlss.evaluate(context, cmd, &frame)
            }
            // (Run once the commands before it are submitted: see `take_metal_job`.)
            #[cfg(target_os = "macos")]
            (Backend::MetalFx, Engine::MetalFx(..)) => {
                let images = crate::metalfx::Images {
                    color: in_color.image,
                    depth: in_depth.image,
                    motion: in_motion.image,
                    reactive: in_reactive.image,
                    output: target.image,
                };
                self.metal_job.set(Some(crate::metalfx::Job { images, jitter: job.jitter, reset: job.reset }));
                Ok(())
            }
            _ => Err("its kit and upscaler differ".into()),
        };
        if ran.is_err() {
            // Back as they were, for the stretch.
            barriers(d, cmd, &inputs.each_ref().map(|given| (given.image.image, given.aspect, Self::KIT_READ, given.held)));
        }
        ran
    }

    /// Development aid (`SB4_DUMP_MOTION`): the last picture's motion vectors and mask as the
    /// upscaler took them, ready to be copied from.
    /// (Not where the kit takes the mask in a format of its own, as DLSS does.)
    pub(crate) fn motion_inputs(&self) -> Option<[&Image; 2]> {
        match &self.inputs {
            [_, _, Some(motion), Some(reactive)] if reactive.format == REACTIVE_FORMAT => Some([motion, reactive]),
            _ => None,
        }
    }

    /// Shuts the kit down for good: with the swapchain gone, before the device is.
    pub(crate) fn shut_down(&self) {
        self.backend.shut_down();
    }

    /// Lets go of the kit's upscaler and the images (with the GPU idle).
    pub(crate) fn destroy(&mut self, gpu: &Gpu, alloc: &mut Allocator) {
        self.stop_engine(gpu, alloc);
        if let Some(mut passes) = self.own.take() {
            passes.destroy(&gpu.device);
        }
        if let Some(pass) = self.between.take() {
            pass.destroy(&gpu.device);
        }
        if let Some(pass) = self.sky_albedo.take() {
            pass.destroy(&gpu.device);
        }
        if let Some(pass) = self.linear_pass.take() {
            pass.destroy(&gpu.device);
        }
        if let Some(steady) = self.steady.take() {
            steady.destroy(gpu, alloc);
        }
        let images = std::mem::take(&mut self.inputs).into_iter().flatten().chain(self.output.take()).chain(self.moved.take()).chain(self.kept_depth.take()).chain(self.kept_color.take()).chain(self.kept_mask.take()).chain(self.kit_output.take()).chain(self.linear.take()).chain(self.exposure.take());
        for image in images {
            gpu.destroy_image(alloc, &image);
        }
    }
}

/// Development aid (`SB4_DUMP_MOTION`): a picture of motion vectors (`width`×`height`, two
/// 16-bit floats a pixel, in pixels) and their mask (a byte a pixel), as 8-bit RGB: red and
/// green half-way where nothing moved, their range 8 pixels of motion either way, across and
/// down; blue the mask.
pub(crate) fn motion_picture(width: u32, height: u32, motion: &[u8], reactive: &[u8]) -> Vec<u8> {
    let n = width as usize * height as usize;
    let mut rgb = Vec::with_capacity(n * 3);
    for i in 0..n {
        let x = crate::hdr::half(u16::from_le_bytes([motion[4 * i], motion[4 * i + 1]]));
        let y = crate::hdr::half(u16::from_le_bytes([motion[4 * i + 2], motion[4 * i + 3]]));
        let channel = |v: f32| ((0.5 + v / 16.0).clamp(0.0, 1.0) * 255.0).round() as u8;
        rgb.extend([channel(x), channel(y), reactive[i]]);
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stretched_picture_takes_no_finer_textures() {
        // Nothing gathers it back up: finer textures would only shimmer.
        assert_eq!(Upscale::new(Backend::Stretch, 1.5, false).lod_bias(), 0.0);
    }

    #[test]
    fn the_kit_makes_as_many_pictures_as_the_screen_needs() {
        let per_second = |hz| (1.0 / kit_interval(hz).as_secs_f64()).round() as u32;
        assert_eq!([Some(160), Some(60), None, Some(24), Some(0)].map(per_second), [240, 90, 90, 90, 90]);
        // Without a kit every picture is whole, and so shown as it is drawn.
        let mut upscale = Upscale::new(Backend::Stretch, 1.5, false);
        upscale.plan(true, Some(175), std::time::Duration::ZERO);
        assert!(upscale.whole && !upscale.goes_between());
    }

    #[test]
    fn a_kit_is_made_once_the_window_keeps_its_size() {
        let e = |width, height| vk::Extent2D { width, height };
        let (small, large) = ((e(1142, 449), e(1712, 673)), (e(2283, 898), e(3424, 1346)));
        let mut upscale = Upscale::new(Backend::Stretch, 1.5, false);
        // From the start at once.
        assert!(upscale.settled(small) && upscale.settled(small));
        // Another size: not until it has stayed; back at the one made already, at once.
        assert!(!upscale.settled(large) && !upscale.settled(large));
        upscale.engine_sizes = Some(small);
        assert!(upscale.settled(small) && !upscale.settled(large));
        std::thread::sleep(SETTLES);
        assert!(upscale.settled(large));
    }

    #[test]
    fn a_kit_is_never_given_more_than_it_shows() {
        let e = |width, height| vk::Extent2D { width, height };
        // Native, a pixel over from rounding: what is shown.
        assert_eq!(kit_input(e(1921, 1081), e(1920, 1080)), e(1920, 1080));
        assert_eq!(kit_input(e(1920, 1081), e(1920, 1080)), e(1920, 1080));
        // Smaller, as drawn.
        assert_eq!(kit_input(e(1280, 720), e(1920, 1080)), e(1280, 720));
        assert_eq!(kit_input(e(1921, 720), e(1920, 1080)), e(1920, 720));
    }

    #[test]
    fn the_jitter_covers_the_pixel_evenly_and_comes_round_again() {
        let n = phases(1.5);
        assert_eq!(n, 18);
        let all: Vec<[f32; 2]> = (0..n).map(|i| jitter(i, n)).collect();
        assert!(all.iter().all(|j| j.iter().all(|v| (-0.5..0.5).contains(v))));
        // Its average is near the pixel's middle, and no two are alike.
        let mean = all.iter().fold([0.0f32; 2], |m, j| [m[0] + j[0] / n as f32, m[1] + j[1] / n as f32]);
        assert!(mean[0].abs() < 0.05 && mean[1].abs() < 0.05, "{mean:?}");
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| b != a));
        }
        assert_eq!(jitter(n, n), jitter(0, n));
        // More pictures for a bigger stretch, within the kits' range.
        assert!(phases(3.0) > phases(2.0) && phases(1.0) == 8 && phases(10.0) == 72);
    }

    #[test]
    fn the_camera_comes_back_out_of_its_projection() {
        let (near, far, fov_y) = (10.0f32, 50000.0f32, 45f32.to_radians());
        let p2 = 1.0 / (fov_y / 2.0).tan();
        let p4 = -near / (far - near);
        let p5 = -(far * near) / (far - near);
        let camera = Camera::from_projection(p2, p4, p5).unwrap();
        assert!((camera.near - near).abs() / near < 1e-3, "{camera:?}");
        assert!((camera.far - far).abs() / far < 1e-3, "{camera:?}");
        assert!((camera.fov_y - fov_y).abs() < 1e-5, "{camera:?}");
        // The hardware's depth at the planes, as the projection gives it.
        let ndc = |z: f32| -p4 - p5 / z;
        assert!((ndc(-near) + 1.0).abs() < 1e-4 && ndc(-far).abs() < 1e-4);
        assert_eq!(Camera::from_projection(0.0, p4, p5), None);
        assert_eq!(Camera::from_projection(p2, 0.0, 0.0), None, "orthographic");
    }
}
