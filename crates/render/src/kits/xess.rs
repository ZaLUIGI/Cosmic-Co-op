//! Intel XeSS SDK 3.0.2's upscaler (XeSS-SR) on Vulkan (`xess.h`, `xess_vk.h`), declared as those
//! headers lay it out (packed to 8, which is how x64 lays these out anyway). It asks for
//! instance and device extensions and features of its own, so it is loaded before the GPU is
//! set up (see [`crate::gpu::KitNeeds`]).

use super::Library;
use ash::vk;
use std::ffi::{CStr, c_char, c_void};

/// The program the game loads.
pub(crate) const PROGRAM: &str = "libxess.dll";

const SUCCESS: i32 = 0;

// `xess_quality_settings_t`.
const ULTRA_PERFORMANCE: i32 = 100;
const PERFORMANCE: i32 = 101;
const BALANCED: i32 = 102;
const QUALITY: i32 = 103;
const ULTRA_QUALITY: i32 = 104;
const AA: i32 = 106;

// `xess_init_flags_t`.
const RESPONSIVE_PIXEL_MASK: u32 = 1 << 3;
const LDR_INPUT_COLOR: u32 = 1 << 6;

// `xess_logging_level_t`.
const LOG_WARNING: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Size {
    x: u32,
    y: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    reserved: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ImageViewInfo {
    image_view: vk::ImageView,
    image: vk::Image,
    subresource_range: vk::ImageSubresourceRange,
    format: vk::Format,
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Default)]
struct ExecuteParams {
    color: ImageViewInfo,
    velocity: ImageViewInfo,
    depth: ImageViewInfo,
    exposure_scale: ImageViewInfo,
    responsive_pixel_mask: ImageViewInfo,
    output: ImageViewInfo,
    jitter_offset_x: f32,
    jitter_offset_y: f32,
    exposure_scale_value: f32,
    reset_history: u32,
    input_width: u32,
    input_height: u32,
    input_color_base: Size,
    input_motion_vector_base: Size,
    input_depth_base: Size,
    input_responsive_mask_base: Size,
    reserved0: Size,
    output_color_base: Size,
}

#[repr(C)]
#[derive(Default)]
struct InitParams {
    output_resolution: Size,
    quality_setting: i32,
    init_flags: u32,
    creation_node_mask: u32,
    visible_node_mask: u32,
    temp_buffer_heap: vk::DeviceMemory,
    buffer_heap_offset: u64,
    temp_texture_heap: vk::DeviceMemory,
    texture_heap_offset: u64,
    pipeline_cache: vk::PipelineCache,
}

type Log = unsafe extern "C" fn(message: *const c_char, level: i32);

type GetVersion = unsafe extern "C" fn(version: *mut Version) -> i32;
type RequiredInstanceExtensions = unsafe extern "C" fn(count: *mut u32, names: *mut *const *const c_char, min_api: *mut u32) -> i32;
type RequiredDeviceExtensions =
    unsafe extern "C" fn(instance: vk::Instance, physical: vk::PhysicalDevice, count: *mut u32, names: *mut *const *const c_char) -> i32;
type RequiredDeviceFeatures = unsafe extern "C" fn(instance: vk::Instance, physical: vk::PhysicalDevice, features: *mut *mut c_void) -> i32;
type CreateContext = unsafe extern "C" fn(instance: vk::Instance, physical: vk::PhysicalDevice, device: vk::Device, context: *mut *mut c_void) -> i32;
type Init = unsafe extern "C" fn(context: *mut c_void, params: *const InitParams) -> i32;
type Execute = unsafe extern "C" fn(context: *mut c_void, cmd: vk::CommandBuffer, params: *const ExecuteParams) -> i32;
type DestroyContext = unsafe extern "C" fn(context: *mut c_void) -> i32;
type OptimalInputResolution =
    unsafe extern "C" fn(context: *mut c_void, output: *const Size, quality: i32, optimal: *mut Size, min: *mut Size, max: *mut Size) -> i32;
type SetLoggingCallback = unsafe extern "C" fn(context: *mut c_void, level: i32, callback: Log) -> i32;

unsafe extern "C" fn log(message: *const c_char, level: i32) {
    if message.is_null() {
        return;
    }
    let kind = if level >= 3 { "error" } else { "warning" };
    eprintln!("[render] XeSS {kind}: {}", unsafe { CStr::from_ptr(message) }.to_string_lossy());
}

/// XeSS's program, loaded.
pub(crate) struct Xess {
    get_version: GetVersion,
    instance_extensions: RequiredInstanceExtensions,
    device_extensions: RequiredDeviceExtensions,
    device_features: RequiredDeviceFeatures,
    create: CreateContext,
    init: Init,
    execute: Execute,
    destroy: DestroyContext,
    optimal_input: OptimalInputResolution,
    set_logging: SetLoggingCallback,
    _library: Library,
}

/// The XeSS preset whose range of sizes takes a picture drawn `ratio` times smaller than it is
/// shown (XeSS 1.3's ranges, each from 1x to its own), or none past the largest.
fn quality_for(ratio: f32, same_size: bool) -> Option<i32> {
    let slack = 0.01;
    Some(match ratio {
        _ if same_size => AA,
        r if r <= 1.5 + slack => ULTRA_QUALITY,
        r if r <= 1.7 + slack => QUALITY,
        r if r <= 2.0 + slack => BALANCED,
        r if r <= 2.3 + slack => PERFORMANCE,
        r if r <= 3.0 + slack => ULTRA_PERFORMANCE,
        _ => return None,
    })
}

impl Xess {
    pub(crate) fn load(path: &std::path::Path) -> Result<Xess, String> {
        let library = Library::open(path)?;
        unsafe {
            Ok(Xess {
                get_version: library.function(c"xessGetVersion")?,
                instance_extensions: library.function(c"xessVKGetRequiredInstanceExtensions")?,
                device_extensions: library.function(c"xessVKGetRequiredDeviceExtensions")?,
                device_features: library.function(c"xessVKGetRequiredDeviceFeatures")?,
                create: library.function(c"xessVKCreateContext")?,
                init: library.function(c"xessVKInit")?,
                execute: library.function(c"xessVKExecute")?,
                destroy: library.function(c"xessDestroyContext")?,
                optimal_input: library.function(c"xessGetOptimalInputResolution")?,
                set_logging: library.function(c"xessSetLoggingCallback")?,
                _library: library,
            })
        }
    }

    /// Its version, as "major.minor.patch".
    pub(crate) fn version(&self) -> String {
        let mut v = Version::default();
        match unsafe { (self.get_version)(&mut v) } {
            SUCCESS => format!("{}.{}.{}", v.major, v.minor, v.patch),
            code => format!("(unknown: code {code})"),
        }
    }

    /// An upscaler on `device` (made with what [`KitNeeds`](crate::gpu::KitNeeds) asked for).
    pub(crate) fn context(&self, instance: vk::Instance, physical: vk::PhysicalDevice, device: vk::Device) -> Result<Context, String> {
        let mut context: *mut c_void = std::ptr::null_mut();
        let code = unsafe { (self.create)(instance, physical, device, &mut context) };
        if code != SUCCESS || context.is_null() {
            return Err(format!("XeSS could not be started on this graphics card (XeSS code {code})"));
        }
        unsafe { (self.set_logging)(context, LOG_WARNING, log) };
        Ok(Context { context: context as usize, ready: None })
    }

    /// Readies `context` for pictures drawn at `input` and shown at `output` (a blocking call;
    /// the GPU must be done with the context's work before). Nothing is done when it is ready
    /// for these already.
    pub(crate) fn fit(&self, context: &mut Context, input: vk::Extent2D, output: vk::Extent2D, cache: vk::PipelineCache) -> Result<(), String> {
        if context.ready.is_some_and(|(i, o)| i == input && o == output) {
            return Ok(());
        }
        context.ready = None;
        let ratio = (output.width as f32 / input.width.max(1) as f32).max(output.height as f32 / input.height.max(1) as f32);
        let quality = quality_for(ratio, input == output).ok_or_else(|| format!("XeSS takes pictures at most 3x smaller than shown, not {ratio:.2}x"))?;
        let out = Size { x: output.width, y: output.height };
        // (Its pipelines made with the renderer's cache, which is kept from one run to the next:
        // given none, XeSS compiled every one of its shaders anew at each start and at each new
        // size of the window, all frames waiting.)
        let params = InitParams { output_resolution: out, quality_setting: quality, init_flags: LDR_INPUT_COLOR | RESPONSIVE_PIXEL_MASK, pipeline_cache: cache, ..Default::default() };
        let code = unsafe { (self.init)(context.raw(), &params) };
        if code != SUCCESS {
            return Err(format!("XeSS could not be readied for {}x{} (XeSS code {code})", output.width, output.height));
        }
        let (mut optimal, mut min, mut max) = (Size::default(), Size::default(), Size::default());
        let code = unsafe { (self.optimal_input)(context.raw(), &out, quality, &mut optimal, &mut min, &mut max) };
        let fits = code == SUCCESS && (min.x..=max.x).contains(&input.width) && (min.y..=max.y).contains(&input.height);
        if !fits && input != output {
            return Err(format!(
                "XeSS takes {}x{} to {}x{} for {}x{}, not {}x{}",
                min.x, min.y, max.x, max.y, output.width, output.height, input.width, input.height
            ));
        }
        eprintln!("[render] XeSS (its library {}): {}x{} drawn, {}x{} shown", self.version(), input.width, input.height, output.width, output.height);
        context.ready = Some((input, output));
        Ok(())
    }

    /// Records the upscaling of one picture into `cmd`: the inputs in `SHADER_READ_ONLY_OPTIMAL`,
    /// the output in `GENERAL`, and left so.
    pub(crate) fn execute(&self, context: &Context, cmd: vk::CommandBuffer, frame: &Frame) -> Result<(), String> {
        let Some((input, _)) = context.ready else { return Err("XeSS is not readied".into()) };
        let params = ExecuteParams {
            color: frame.color.info(),
            velocity: frame.motion.info(),
            depth: frame.depth.info(),
            responsive_pixel_mask: frame.reactive.info(),
            output: frame.output.info(),
            // Both as the game has them: the shift of every draw, and motion, in pixels.
            jitter_offset_x: frame.jitter[0],
            jitter_offset_y: frame.jitter[1],
            exposure_scale_value: 1.0,
            reset_history: frame.reset as u32,
            input_width: input.width,
            input_height: input.height,
            ..Default::default()
        };
        let code = unsafe { (self.execute)(context.context as *mut c_void, cmd, &params) };
        if code != SUCCESS {
            return Err(format!("XeSS could not upscale (XeSS code {code})"));
        }
        Ok(())
    }

    /// Lets go of `context`, with the GPU done with it.
    pub(crate) fn destroy(&self, mut context: Context) {
        unsafe { (self.destroy)(context.raw()) };
    }

    /// The instance extensions XeSS needs, and the least Vulkan version.
    pub(crate) fn instance_needs(&self) -> Result<(Vec<*const c_char>, u32), String> {
        let (mut count, mut names, mut api) = (0u32, std::ptr::null(), 0u32);
        let code = unsafe { (self.instance_extensions)(&mut count, &mut names, &mut api) };
        if code != SUCCESS {
            return Err(format!("XeSS cannot run with this Vulkan (XeSS code {code})"));
        }
        Ok((unsafe { names_of(names, count) }, api))
    }

    /// The device extensions XeSS needs; `features` (a chain of feature structures, from a
    /// `VkPhysicalDeviceFeatures2`) has what it needs set, and becomes the chain to make the
    /// device with.
    pub(crate) fn device_needs(&self, instance: vk::Instance, physical: vk::PhysicalDevice, features: &mut *mut c_void) -> Result<Vec<*const c_char>, String> {
        let (mut count, mut names) = (0u32, std::ptr::null());
        let code = unsafe { (self.device_extensions)(instance, physical, &mut count, &mut names) };
        if code != SUCCESS {
            return Err(format!("XeSS cannot run on this graphics card (XeSS code {code})"));
        }
        let names = unsafe { names_of(names, count) };
        let code = unsafe { (self.device_features)(instance, physical, features) };
        if code != SUCCESS {
            return Err(format!("XeSS cannot run on this graphics card (XeSS code {code})"));
        }
        Ok(names)
    }
}

/// Names XeSS gives (its own memory, kept while it is loaded).
unsafe fn names_of(names: *const *const c_char, count: u32) -> Vec<*const c_char> {
    if names.is_null() {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(names, count as usize) }.to_vec()
}

/// An XeSS upscaler, and the sizes it is readied for (drawn, shown).
pub(crate) struct Context {
    context: usize,
    ready: Option<(vk::Extent2D, vk::Extent2D)>,
}

impl Context {
    fn raw(&mut self) -> *mut c_void {
        self.context as *mut c_void
    }
}

/// An image XeSS is given, with its view.
#[derive(Clone, Copy)]
pub(crate) struct Image {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub format: vk::Format,
    pub extent: vk::Extent2D,
}

impl Image {
    fn info(self) -> ImageViewInfo {
        let aspect = if self.format == vk::Format::D32_SFLOAT { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
        ImageViewInfo {
            image_view: self.view,
            image: self.image,
            subresource_range: vk::ImageSubresourceRange::default().aspect_mask(aspect).level_count(1).layer_count(1),
            format: self.format,
            width: self.extent.width,
            height: self.extent.height,
        }
    }
}

/// One picture's inputs and output, and its facts.
pub(crate) struct Frame {
    pub color: Image,
    pub depth: Image,
    pub motion: Image,
    pub reactive: Image,
    pub output: Image,
    pub jitter: [f32; 2],
    pub reset: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The structures XeSS reads are laid out as its headers lay them out (x64, packed to 8).
    #[test]
    fn the_structures_are_laid_out_as_the_headers_say() {
        assert_eq!(size_of::<ImageViewInfo>(), 48);
        assert_eq!(std::mem::offset_of!(ExecuteParams, jitter_offset_x), 6 * 48);
        assert_eq!(std::mem::offset_of!(ExecuteParams, input_width), 304);
        assert_eq!(std::mem::offset_of!(ExecuteParams, output_color_base), 352);
        assert_eq!(size_of::<ExecuteParams>(), 360);
        assert_eq!(std::mem::offset_of!(InitParams, temp_buffer_heap), 24);
        assert_eq!(size_of::<InitParams>(), 64);
    }

    #[test]
    fn each_quality_takes_the_preset_whose_range_holds_it() {
        assert_eq!(quality_for(1.0, true), Some(AA));
        assert_eq!(quality_for(1.002, false), Some(ULTRA_QUALITY));
        assert_eq!(quality_for(1.5, false), Some(ULTRA_QUALITY));
        assert_eq!(quality_for(1.7, false), Some(QUALITY));
        assert_eq!(quality_for(2.0, false), Some(BALANCED));
        assert_eq!(quality_for(3.0, false), Some(ULTRA_PERFORMANCE));
        assert_eq!(quality_for(3.2, false), None);
    }
}
