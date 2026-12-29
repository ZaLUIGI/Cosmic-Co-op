//! NVIDIA DLSS super resolution, and its frame generation (DLSS-G, with the Reflex and PC
//! latency markers it needs), through NVIDIA Streamline 2.14.16 on Vulkan (`sl.h`,
//! `sl_struct.h`, `sl_consts.h`, `sl_core_types.h`, `sl_core_api.h`, `sl_dlss.h`,
//! `sl_dlss_g.h`, `sl_reflex.h`, `sl_pcl.h`, `sl_helpers_vk.h`), declared as those headers lay
//! it out (x64).
//!
//! Streamline is used the way its guide calls manual hooking: the game keeps its own Vulkan
//! loader and makes its own instance and device, with what Streamline asks of them (see
//! [`crate::gpu::KitNeeds`]); only the swapchain's functions are taken through Streamline's own
//! `vkGetDeviceProcAddr`, so that its common plugin sees each picture presented, the one Vulkan
//! call it hooks for DLSS (`source/plugins/sl.common/common.json` in its SDK; DLSS's plugin
//! hooks none). Nothing of NVIDIA's is linked into the game: `sl.interposer.dll` is loaded at
//! run time from the kit `sb4 build` fetched (pinned by hash), its Windows signature checked
//! first; it loads its plugins (`sl.common.dll`, `sl.dlss.dll`, which loads `nvngx_dlss.dll`)
//! from the same folder, and checks their signatures itself. Its optional updates and the
//! loading of downloaded plugins are not asked for. What the game cannot turn off (its source,
//! `pluginManager.cpp`, `ota.cpp`): its release build starts the NVIDIA driver's own updater
//! at `slInit`, and where the NVIDIA app's DLSS override is on it loads NVIDIA's signed copies
//! of its plugins from the driver's folder in place of these (see PLAN.md).
//!
//! Frame generation, where it is asked for at the start (`sl.dlss_g.dll`, which loads
//! `nvngx_dlssg.dll`, with `sl.reflex.dll` and `sl.pcl.dll`): DLSS-G hooks the swapchain's
//! functions (taken through Streamline already) and presents a picture of its own before each of
//! the game's, made from the depth and motion vectors DLSS is given. It asks for queues of its own
//! (a graphics and a compute queue, and the card's optical-flow queue, alone in its family), which
//! the game makes with its device ([`crate::gpu::KitQueues`]); without the optical-flow queue it
//! runs its optical flow another way (its guide's interop mode). Its Reflex is Streamline's: the
//! game's own (`VK_NV_low_latency2`) is not set up then, and each frame is told to Streamline
//! (its token, Reflex's wait, the PC latency markers) for DLSS-G to match what it presents.
//!
//! DLSS Ray Reconstruction (`sl_dlss_d.h`) is asked for too: where its plugin is found
//! (`sl.dlss_d.dll`, which loads `nvngx_dlssd.dll`; in the kit, or NVIDIA's own copy where the
//! NVIDIA app put one) and runs on the card, it denoises the path tracer's light as it upscales
//! (see PLAN.md, "Path tracing").

use super::Library;
use crate::gpu::{KitQueuePlaces, KitQueues};
use ash::vk;
use ash::vk::Handle;
use std::cell::{Cell, OnceCell, UnsafeCell};
use std::ffi::{CStr, c_char, c_void};
use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The program the game loads.
pub(crate) const PROGRAM: &str = "sl.interposer.dll";

/// `sl::kSDKVersion` of the headers these declarations follow (2.14.16).
const SDK_VERSION: u64 = (2 << 48) | (14 << 32) | (16 << 16) | 0xfedc;

/// `sl::kFeatureDLSS`, `sl::kFeatureReflex`, `sl::kFeaturePCL`, `sl::kFeatureDLSS_G`.
const FEATURE_DLSS: u32 = 0;
const FEATURE_REFLEX: u32 = 3;
const FEATURE_PCL: u32 = 4;
const FEATURE_DLSS_G: u32 = 1000;
/// `sl::kFeatureDLSS_RR`: DLSS Ray Reconstruction, which denoises as it upscales.
const FEATURE_DLSS_RR: u32 = 1001;
static FEATURES: [u32; 2] = [FEATURE_DLSS, FEATURE_DLSS_RR];
/// With frame generation: DLSS-G, and Reflex and PCL, whose markers it needs.
static FEATURES_GENERATING: [u32; 5] = [FEATURE_DLSS, FEATURE_DLSS_RR, FEATURE_DLSS_G, FEATURE_REFLEX, FEATURE_PCL];
/// What frame generation needs beside DLSS.
const GENERATION: [u32; 3] = [FEATURE_DLSS_G, FEATURE_REFLEX, FEATURE_PCL];

fn feature_name(feature: u32) -> &'static str {
    match feature {
        FEATURE_DLSS => "DLSS",
        FEATURE_DLSS_RR => "DLSS Ray Reconstruction",
        FEATURE_DLSS_G => "DLSS frame generation",
        FEATURE_REFLEX => "Streamline's Reflex",
        FEATURE_PCL => "Streamline's PC latency markers",
        _ => "a Streamline feature",
    }
}

/// `VK_NV_optical_flow` (not in this `ash`'s extension modules).
const OPTICAL_FLOW: &CStr = c"VK_NV_optical_flow";

/// Without an application id from NVIDIA, Streamline asks for the engine and a project id: the
/// engine is "custom" (FaceShip's own renderer), and this the project's id.
const PROJECT_ID: &CStr = c"0b6f1c52-8e3d-4a7b-9f21-5c8e4d2a7f63";
const ENGINE_VERSION: &CStr = c"sb4-render";

/// `sl::Result::eOk`; the rest by name (`sl_result.h`), as they are said.
const OK: i32 = 0;
const RESULTS: [&str; 40] = [
    "ok",
    "input or output error",
    "the graphics driver is out of date",
    "Windows is out of date",
    "Windows' hardware-accelerated GPU scheduling is off",
    "the device was not created",
    "no supported graphics card was found",
    "this graphics card is not supported",
    "its plugins were not found",
    "a Vulkan error",
    "a DXGI error",
    "a Direct3D error",
    "an NRD error",
    "an NVAPI error",
    "a Reflex error",
    "NGX failed",
    "a JSON error",
    "a proxy is missing",
    "a resource state is missing",
    "the integration is wrong",
    "an input is missing",
    "it is not initialised",
    "the computation failed",
    "slInit was not called",
    "an exception was caught",
    "a parameter is wrong",
    "constants are missing",
    "constants were given twice",
    "an API is missing or wrong",
    "the common constants are missing",
    "the interface is not supported",
    "the feature is missing",
    "the feature is not supported",
    "the feature's hooks are missing",
    "the feature failed to load",
    "the feature's priority is wrong",
    "the feature lacks what it depends on",
    "the feature manager is in a wrong state",
    "the state is wrong",
    "video memory ran out",
];

/// What a Streamline result code says.
fn said(code: i32) -> String {
    usize::try_from(code).ok().and_then(|i| RESULTS.get(i)).map_or_else(|| format!("Streamline code {code}"), |s| s.to_string())
}

// `sl::PreferenceFlags`.
const DISABLE_CL_STATE_TRACKING: u64 = 1 << 0;
const USE_MANUAL_HOOKING: u64 = 1 << 2;
const USE_FRAME_BASED_RESOURCE_TAGGING: u64 = 1 << 7;
// `sl::LogLevel`, `sl::LogType`.
const LOG_DEFAULT: u32 = 1;
const LOG_WARN: u32 = 1;
// `sl::EngineType::eCustom`, `sl::RenderAPI::eVulkan`.
const ENGINE_CUSTOM: u32 = 0;
const RENDER_VULKAN: u32 = 2;
// `sl::FeatureRequirementFlags::eVulkanSupported`.
const VULKAN_SUPPORTED: u32 = 1 << 2;
// `sl::ResourceType::eTex2d`, `sl::ResourceLifecycle::eValidUntilPresent`.
const TEX2D: u8 = 0;
/// `sl::ResourceLifecycle`.
const ONLY_VALID_NOW: u32 = 0;
const VALID_UNTIL_PRESENT: u32 = 1;
// Buffer types.
const DEPTH: u32 = 0;
const MOTION_VECTORS: u32 = 1;
const SCALING_INPUT_COLOR: u32 = 3;
const SCALING_OUTPUT_COLOR: u32 = 4;
const ALBEDO: u32 = 7;
const SPECULAR_ALBEDO: u32 = 8;
const EXPOSURE: u32 = 13;
const NORMAL_ROUGHNESS: u32 = 14;
const BIAS_CURRENT_COLOR_HINT: u32 = 29;
/// The swapchain's picture, tagged (with no image) for the part of it DLSS-G works on.
const BACKBUFFER: u32 = 53;
// `sl::DLSSDNormalRoughnessMode::ePacked`: the roughness in the normals' w.
const PACKED: u32 = 1;
// `sl::Boolean`.
const FALSE: u8 = 0;
const TRUE: u8 = 1;
const INVALID: u8 = 2;
const INVALID_FLOAT: f32 = f32::MAX;

// `sl::DLSSMode`.
const MAX_PERFORMANCE: u32 = 1;
const BALANCED: u32 = 2;
const MAX_QUALITY: u32 = 3;
const ULTRA_PERFORMANCE: u32 = 4;
const DLAA: u32 = 6;

/// `sl::DLSSGMode`, and of `sl::DLSSGFlags` the one used: what DLSS-G made is kept while it is
/// off, so it comes back on without a stall.
const DLSSG_OFF: u32 = 0;
const DLSSG_ON: u32 = 1;
const RETAIN_RESOURCES_WHEN_OFF: u32 = 1 << 3;

/// `sl::ReflexMode`.
const REFLEX_LOW_LATENCY: u32 = 1;
const REFLEX_LOW_LATENCY_WITH_BOOST: u32 = 2;

/// `sl::PCLMarker`s the game sets, each for the frame of [`Dlss::begin_frame`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Marker {
    SimulationStart = 0,
    SimulationEnd = 1,
    RenderSubmitStart = 2,
    RenderSubmitEnd = 3,
    PresentStart = 4,
    PresentEnd = 5,
}

/// `sl::StructType`: a GUID.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StructType {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> StructType {
    StructType { data1, data2, data3, data4 }
}

const PREFERENCES: StructType = guid(0x1ca10965, 0xbf8e, 0x432b, [0x8d, 0xa1, 0x67, 0x16, 0xd8, 0x79, 0xfb, 0x14]);
const RESOURCE: StructType = guid(0x3a9d70cf, 0x2418, 0x4b72, [0x83, 0x91, 0x13, 0xf8, 0x72, 0x1c, 0x72, 0x61]);
const RESOURCE_TAG: StructType = guid(0x4c6a5aad, 0xb445, 0x496c, [0x87, 0xff, 0x1a, 0xf3, 0x84, 0x5b, 0xe6, 0x53]);
const VIEWPORT: StructType = guid(0x171b6435, 0x9b3c, 0x4fc8, [0x99, 0x94, 0xfb, 0xe5, 0x25, 0x69, 0xaa, 0xa4]);
const FEATURE_REQUIREMENTS: StructType = guid(0x66714097, 0xac6d, 0x4bc6, [0x89, 0x15, 0x1e, 0x0f, 0x55, 0xa6, 0xb6, 0x1f]);
const FEATURE_VERSION: StructType = guid(0x6d5b51f0, 0x076b, 0x486d, [0x99, 0x95, 0x5a, 0x56, 0x10, 0x43, 0xf5, 0xc1]);
const ADAPTER_INFO: StructType = guid(0x0677315f, 0xa746, 0x4492, [0x9f, 0x42, 0xcb, 0x61, 0x42, 0xc9, 0xc3, 0xd4]);
const CONSTANTS: StructType = guid(0xdcd35ad7, 0x4e4a, 0x4bad, [0xa9, 0x0c, 0xe0, 0xc4, 0x9e, 0xb2, 0x3a, 0xfe]);
const VULKAN_INFO: StructType = guid(0x0eed6fd5, 0x82cd, 0x43a9, [0xbd, 0xb5, 0x47, 0xa5, 0xba, 0x2f, 0x45, 0xd6]);
const DLSS_OPTIONS: StructType = guid(0x6ac826e4, 0x4c61, 0x4101, [0xa9, 0x2d, 0x63, 0x8d, 0x42, 0x10, 0x57, 0xb8]);
const DLSS_OPTIMAL_SETTINGS: StructType = guid(0xef1d0957, 0xfd58, 0x4df7, [0xb5, 0x04, 0x8b, 0x69, 0xd8, 0xaa, 0x6b, 0x76]);
const DLSSG_OPTIONS: StructType = guid(0xfac5f1cb, 0x2dfd, 0x4f36, [0xa1, 0xe6, 0x3a, 0x9e, 0x86, 0x52, 0x56, 0xc5]);
const DLSSG_STATE: StructType = guid(0xcc8ac8e1, 0xa179, 0x44f5, [0x97, 0xfa, 0xe7, 0x41, 0x12, 0xf9, 0xbc, 0x61]);
const REFLEX_OPTIONS: StructType = guid(0xf03af81a, 0x6d0b, 0x4902, [0xa6, 0x51, 0xc4, 0x96, 0x5e, 0x21, 0x54, 0x34]);
const DLSSD_OPTIONS: StructType = guid(0x0ad87504, 0x774e, 0x4bf3, [0x96, 0x33, 0xa4, 0x4d, 0x1f, 0x7f, 0x9c, 0xb8]);
const DLSSD_OPTIMAL_SETTINGS: StructType = guid(0xfbd0c637, 0xa28f, 0x41f2, [0xbc, 0x91, 0xb4, 0x21, 0xfa, 0xee, 0x8e, 0x1e]);

/// `sl::BaseStructure`, which every structure begins with.
#[repr(C)]
struct Base {
    next: *mut Base,
    kind: StructType,
    version: usize,
}

impl Base {
    const fn new(kind: StructType, version: usize) -> Base {
        Base { next: std::ptr::null_mut(), kind, version }
    }
}

/// `sl::Version`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Version {
    major: u32,
    minor: u32,
    build: u32,
}

impl Version {
    fn text(self) -> String {
        format!("{}.{}.{}", self.major, self.minor, self.build)
    }
}

/// `sl::Extent`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Extent {
    top: u32,
    left: u32,
    width: u32,
    height: u32,
}

impl Extent {
    fn of(size: vk::Extent2D) -> Extent {
        Extent { top: 0, left: 0, width: size.width, height: size.height }
    }
}

type LogCallback = unsafe extern "C" fn(kind: u32, message: *const c_char);

/// `sl::Preferences` (version 1).
#[repr(C)]
struct Preferences {
    base: Base,
    show_console: bool,
    log_level: u32,
    paths_to_plugins: *const *const u16,
    num_paths_to_plugins: u32,
    path_to_logs_and_data: *const u16,
    allocate_callback: *const c_void,
    release_callback: *const c_void,
    log_message_callback: Option<LogCallback>,
    flags: u64,
    features_to_load: *const u32,
    num_features_to_load: u32,
    application_id: u32,
    engine: u32,
    engine_version: *const c_char,
    project_id: *const c_char,
    render_api: u32,
}

/// `sl::FeatureRequirements` (version 2).
#[repr(C)]
struct FeatureRequirements {
    base: Base,
    flags: u32,
    max_num_cpu_threads: u32,
    max_num_viewports: u32,
    num_required_tags: u32,
    required_tags: *const u32,
    os_version_detected: Version,
    os_version_required: Version,
    driver_version_detected: Version,
    driver_version_required: Version,
    vk_num_compute_queues_required: u32,
    vk_num_graphics_queues_required: u32,
    vk_num_device_extensions: u32,
    vk_device_extensions: *const *const c_char,
    vk_num_instance_extensions: u32,
    vk_instance_extensions: *const *const c_char,
    vk_num_features12: u32,
    vk_features12: *const *const c_char,
    vk_num_features13: u32,
    vk_features13: *const *const c_char,
    vk_num_optical_flow_queues_required: u32,
}

/// `sl::FeatureVersion` (version 1).
#[repr(C)]
struct FeatureVersion {
    base: Base,
    sl: Version,
    ngx: Version,
}

/// `sl::AdapterInfo` (version 1).
#[repr(C)]
struct AdapterInfo {
    base: Base,
    device_luid: *mut u8,
    device_luid_size: u32,
    vk_physical_device: *mut c_void,
}

/// `sl::VulkanInfo` (version 3).
#[repr(C)]
struct VulkanInfo {
    base: Base,
    device: vk::Device,
    instance: vk::Instance,
    physical_device: vk::PhysicalDevice,
    compute_queue_index: u32,
    compute_queue_family: u32,
    graphics_queue_index: u32,
    graphics_queue_family: u32,
    optical_flow_queue_index: u32,
    optical_flow_queue_family: u32,
    use_native_optical_flow_mode: bool,
    compute_queue_create_flags: u32,
    graphics_queue_create_flags: u32,
    optical_flow_queue_create_flags: u32,
}

/// `sl::ViewportHandle`.
#[repr(C)]
struct ViewportHandle {
    base: Base,
    value: u32,
}

impl ViewportHandle {
    fn new(value: u32) -> ViewportHandle {
        ViewportHandle { base: Base::new(VIEWPORT, 1), value }
    }
}

/// `sl::Resource` (version 1), as Vulkan has it described.
#[repr(C)]
struct Resource {
    base: Base,
    kind: u8,
    native: *mut c_void,
    memory: *mut c_void,
    view: *mut c_void,
    state: u32,
    width: u32,
    height: u32,
    native_format: u32,
    mip_levels: u32,
    array_layers: u32,
    gpu_virtual_address: u64,
    flags: u32,
    usage: u32,
    internal_flags: u16,
    reserved: u16,
}

/// `sl::ResourceTag` (version 1).
#[repr(C)]
struct ResourceTag {
    base: Base,
    resource: *const Resource,
    kind: u32,
    lifecycle: u32,
    extent: Extent,
}

type Float4x4 = [[f32; 4]; 4];

/// `sl::Constants` (version 2): matrices row major.
#[repr(C)]
struct Constants {
    base: Base,
    camera_view_to_clip: Float4x4,
    clip_to_camera_view: Float4x4,
    clip_to_lens_clip: Float4x4,
    clip_to_prev_clip: Float4x4,
    prev_clip_to_clip: Float4x4,
    jitter_offset: [f32; 2],
    mvec_scale: [f32; 2],
    camera_pinhole_offset: [f32; 2],
    camera_pos: [f32; 3],
    camera_up: [f32; 3],
    camera_right: [f32; 3],
    camera_fwd: [f32; 3],
    camera_near: f32,
    camera_far: f32,
    camera_fov: f32,
    camera_aspect_ratio: f32,
    motion_vectors_invalid_value: f32,
    depth_inverted: u8,
    camera_motion_included: u8,
    motion_vectors_3d: u8,
    reset: u8,
    orthographic_projection: u8,
    motion_vectors_dilated: u8,
    motion_vectors_jittered: u8,
    min_relative_linear_depth_object_separation: f32,
}

/// `sl::DLSSOptions` (version 3).
#[repr(C)]
struct DlssOptions {
    base: Base,
    mode: u32,
    output_width: u32,
    output_height: u32,
    sharpness: f32,
    pre_exposure: f32,
    exposure_scale: f32,
    color_buffers_hdr: u8,
    indicator_invert_axis_x: u8,
    indicator_invert_axis_y: u8,
    dlaa_preset: u32,
    quality_preset: u32,
    balanced_preset: u32,
    performance_preset: u32,
    ultra_performance_preset: u32,
    ultra_quality_preset: u32,
    use_auto_exposure: u8,
    alpha_upscaling_enabled: u8,
}

impl DlssOptions {
    /// `mode` for pictures shown at `output`: the picture given as a perceptual one in 0 to 1
    /// (not HDR), its exposure 1 (given as an image too), each mode's own preset.
    fn new(mode: u32, output: vk::Extent2D) -> DlssOptions {
        DlssOptions {
            base: Base::new(DLSS_OPTIONS, 3),
            mode,
            output_width: output.width,
            output_height: output.height,
            sharpness: 0.0,
            pre_exposure: 1.0,
            exposure_scale: 1.0,
            color_buffers_hdr: FALSE,
            indicator_invert_axis_x: FALSE,
            indicator_invert_axis_y: FALSE,
            dlaa_preset: 0,
            quality_preset: 0,
            balanced_preset: 0,
            performance_preset: 0,
            ultra_performance_preset: 0,
            ultra_quality_preset: 0,
            use_auto_exposure: FALSE,
            alpha_upscaling_enabled: FALSE,
        }
    }
}

/// `sl::DLSSDOptions` (version 3): DLSS Ray Reconstruction's.
#[repr(C)]
struct DlssdOptions {
    base: Base,
    mode: u32,
    output_width: u32,
    output_height: u32,
    sharpness: f32,
    pre_exposure: f32,
    exposure_scale: f32,
    color_buffers_hdr: u8,
    indicator_invert_axis_x: u8,
    indicator_invert_axis_y: u8,
    normal_roughness_mode: u32,
    world_to_camera_view: Float4x4,
    camera_view_to_world: Float4x4,
    alpha_upscaling_enabled: u8,
    dlaa_preset: u32,
    quality_preset: u32,
    balanced_preset: u32,
    performance_preset: u32,
    ultra_performance_preset: u32,
    ultra_quality_preset: u32,
}

impl DlssdOptions {
    /// `mode` for pictures shown at `output`: the picture given as light, added up as the
    /// console adds it (HDR: not a tone-mapped picture), its exposure 1; the normals, with the
    /// roughness in their w, in the camera's space, which is the path tracer's world (so both
    /// matrices are the identity); each mode's own preset.
    fn new(mode: u32, output: vk::Extent2D) -> DlssdOptions {
        DlssdOptions {
            base: Base::new(DLSSD_OPTIONS, 3),
            mode,
            output_width: output.width,
            output_height: output.height,
            sharpness: 0.0,
            pre_exposure: 1.0,
            exposure_scale: 1.0,
            color_buffers_hdr: TRUE,
            indicator_invert_axis_x: FALSE,
            indicator_invert_axis_y: FALSE,
            normal_roughness_mode: PACKED,
            world_to_camera_view: IDENTITY,
            camera_view_to_world: IDENTITY,
            alpha_upscaling_enabled: FALSE,
            dlaa_preset: 0,
            quality_preset: 0,
            balanced_preset: 0,
            performance_preset: 0,
            ultra_performance_preset: 0,
            ultra_quality_preset: 0,
        }
    }
}

/// `sl::DLSSOptimalSettings` (version 1), as `sl::DLSSDOptimalSettings` is too.
#[repr(C)]
#[derive(Default)]
struct DlssOptimalSettings {
    optimal_render_width: u32,
    optimal_render_height: u32,
    optimal_sharpness: f32,
    render_width_min: u32,
    render_height_min: u32,
    render_width_max: u32,
    render_height_max: u32,
}

#[repr(C)]
struct DlssOptimalSettingsOut {
    base: Base,
    settings: DlssOptimalSettings,
}

/// `sl::DLSSGOptions` (version 5).
#[repr(C)]
struct DlssgOptions {
    base: Base,
    mode: u32,
    num_frames_to_generate: u32,
    flags: u32,
    dynamic_res_width: u32,
    dynamic_res_height: u32,
    num_back_buffers: u32,
    mvec_depth_width: u32,
    mvec_depth_height: u32,
    color_width: u32,
    color_height: u32,
    color_buffer_format: u32,
    mvec_buffer_format: u32,
    depth_buffer_format: u32,
    hud_less_buffer_format: u32,
    ui_buffer_format: u32,
    on_error_callback: *const c_void,
    reserved15: u8,
    queue_parallelism_mode: u32,
    enable_user_interface_recomposition: u8,
    dynamic_target_frame_rate: f32,
}

impl DlssgOptions {
    /// `mode`, one picture generated before each of the game's, the rest as the header has it.
    fn new(mode: u32) -> DlssgOptions {
        DlssgOptions {
            base: Base::new(DLSSG_OPTIONS, 5),
            mode,
            num_frames_to_generate: 1,
            flags: RETAIN_RESOURCES_WHEN_OFF,
            dynamic_res_width: 0,
            dynamic_res_height: 0,
            num_back_buffers: 0,
            mvec_depth_width: 0,
            mvec_depth_height: 0,
            color_width: 0,
            color_height: 0,
            color_buffer_format: 0,
            mvec_buffer_format: 0,
            depth_buffer_format: 0,
            hud_less_buffer_format: 0,
            ui_buffer_format: 0,
            on_error_callback: std::ptr::null(),
            reserved15: INVALID,
            queue_parallelism_mode: 0,
            enable_user_interface_recomposition: FALSE,
            dynamic_target_frame_rate: 0.0,
        }
    }
}

/// `sl::DLSSGState` (version 4).
#[repr(C)]
struct DlssgState {
    base: Base,
    estimated_vram_usage_in_bytes: u64,
    status: u32,
    min_width_or_height: u32,
    num_frames_actually_presented: u32,
    num_frames_to_generate_max: u32,
    reserved4: u8,
    is_vsync_support_available: u8,
    inputs_processing_completion_fence: *mut c_void,
    last_present_inputs_processing_completion_fence_value: u64,
    is_dynamic_mfg_supported: u8,
}

/// Why DLSS-G cannot generate pictures, from the bits of its `sl::DLSSGStatus`.
/// DLSS-G's status bits that last (the HDR picture's kind, the swapchain's picture not asked
/// for); the others pass (the window too small, Reflex not seen yet, one frame's camera values).
const LASTING: u32 = (1 << 2) | (1 << 4);

/// What DLSS-G did with a frame (see [`Dlss::generation_state`]).
pub(crate) struct Generated {
    /// Pictures presented for it.
    pub pictures: u32,
    /// Why it made none, where that passes.
    pub passing: Option<String>,
}

fn status_text(status: u32, min_size: u32) -> String {
    let reasons: Vec<String> = [
        (1 << 0, format!("the window is too small for it (at least {min_size} pixels each way)")),
        (1 << 1, "it found no Reflex at work".into()),
        (1 << 2, "it takes no HDR pictures of this kind".into()),
        (1 << 3, "the camera's values it was given are not valid".into()),
        (1 << 4, "the swapchain's picture was not asked for".into()),
    ]
    .into_iter()
    .filter(|(bit, _)| status & bit != 0)
    .map(|(_, reason)| reason)
    .collect();
    match reasons.is_empty() {
        true => format!("status {status:#x}"),
        false => reasons.join(", "),
    }
}

/// `sl::ReflexOptions` (version 1).
#[repr(C)]
struct ReflexOptions {
    base: Base,
    mode: u32,
    frame_limit_us: u32,
    use_markers_to_optimize: bool,
    virtual_key: u16,
    id_thread: u32,
}

type Init = unsafe extern "C" fn(preferences: *const Preferences, sdk_version: u64) -> i32;
type Shutdown = unsafe extern "C" fn() -> i32;
type IsFeatureSupported = unsafe extern "C" fn(feature: u32, adapter: *const AdapterInfo) -> i32;
type GetFeatureRequirements = unsafe extern "C" fn(feature: u32, requirements: *mut FeatureRequirements) -> i32;
type GetFeatureVersion = unsafe extern "C" fn(feature: u32, version: *mut FeatureVersion) -> i32;
type SetVulkanInfo = unsafe extern "C" fn(info: *const VulkanInfo) -> i32;
type GetFeatureFunction = unsafe extern "C" fn(feature: u32, name: *const c_char, function: *mut *mut c_void) -> i32;
type GetNewFrameToken = unsafe extern "C" fn(token: *mut *mut c_void, frame_index: *const u32) -> i32;
type SetConstants = unsafe extern "C" fn(values: *const Constants, frame: *const c_void, viewport: *const ViewportHandle) -> i32;
type SetTagForFrame =
    unsafe extern "C" fn(frame: *const c_void, viewport: *const ViewportHandle, tags: *const ResourceTag, count: u32, cmd: *mut c_void) -> i32;
type EvaluateFeature = unsafe extern "C" fn(feature: u32, frame: *const c_void, inputs: *const *const Base, count: u32, cmd: *mut c_void) -> i32;
type FreeResources = unsafe extern "C" fn(feature: u32, viewport: *const ViewportHandle) -> i32;
type DlssGetOptimalSettings = unsafe extern "C" fn(options: *const DlssOptions, settings: *mut DlssOptimalSettingsOut) -> i32;
type DlssSetOptions = unsafe extern "C" fn(viewport: *const ViewportHandle, options: *const DlssOptions) -> i32;
type SetFeatureLoaded = unsafe extern "C" fn(feature: u32, loaded: bool) -> i32;
type DlssgSetOptions = unsafe extern "C" fn(viewport: *const ViewportHandle, options: *const DlssgOptions) -> i32;
type DlssgGetState = unsafe extern "C" fn(viewport: *const ViewportHandle, state: *mut DlssgState, options: *const DlssgOptions) -> i32;
type ReflexSleep = unsafe extern "C" fn(frame: *const c_void) -> i32;
type ReflexSetOptions = unsafe extern "C" fn(options: *const ReflexOptions) -> i32;
type PclSetMarker = unsafe extern "C" fn(marker: u32, frame: *const c_void) -> i32;
type DlssdGetOptimalSettings = unsafe extern "C" fn(options: *const DlssdOptions, settings: *mut DlssOptimalSettingsOut) -> i32;
type DlssdSetOptions = unsafe extern "C" fn(viewport: *const ViewportHandle, options: *const DlssdOptions) -> i32;

unsafe extern "C" fn log(kind: u32, message: *const c_char) {
    // Its information goes to its own log only; warnings and errors are said.
    if kind < LOG_WARN || message.is_null() {
        return;
    }
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let what = if kind == LOG_WARN { "warning" } else { "error" };
    eprintln!("[render] Streamline {what}: {}", text.trim_end());
}

/// DLSS's own functions, which Streamline gives once it has the device.
struct DlssFunctions {
    optimal_settings: DlssGetOptimalSettings,
    set_options: DlssSetOptions,
}

/// Frame generation's functions (DLSS-G's, Reflex's and PCL's), given once Streamline has the
/// device.
struct GenerationFunctions {
    set_options: DlssgSetOptions,
    get_state: DlssgGetState,
    reflex_sleep: ReflexSleep,
    reflex_options: ReflexSetOptions,
    marker: PclSetMarker,
}

/// What became of frame generation, before the device is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Generation {
    /// Not asked for at the start.
    NotAsked,
    /// Asked for, not yet looked into.
    Asked,
    /// Asked for, but not to be had here (said why): its plugins let go.
    Unavailable,
    /// To be had: its optical flow on the card's own queue of that family, or not (interop).
    Wanted { optical_flow: Option<u32> },
}

/// DLSS Ray Reconstruction's, likewise.
struct DlssdFunctions {
    optimal_settings: DlssdGetOptimalSettings,
    set_options: DlssdSetOptions,
}

/// Streamline, loaded and started (`slInit`), with DLSS asked for.
pub(crate) struct Dlss {
    shutdown: Shutdown,
    is_supported: IsFeatureSupported,
    requirements: GetFeatureRequirements,
    version: GetFeatureVersion,
    set_vulkan_info: SetVulkanInfo,
    get_function: GetFeatureFunction,
    new_frame: GetNewFrameToken,
    set_constants: SetConstants,
    set_tags: SetTagForFrame,
    evaluate: EvaluateFeature,
    free_resources: FreeResources,
    get_device_proc_addr: vk::PFN_vkGetDeviceProcAddr,
    #[cfg_attr(not(windows), allow(dead_code))]
    get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
    set_feature_loaded: Option<SetFeatureLoaded>,
    /// Frame generation was given up before Streamline had the device: its plugins are let go
    /// of once it has.
    unload_pending: Cell<bool>,
    dlss: OnceCell<DlssFunctions>,
    /// Frame generation: what became of it before the device was made, and its functions once
    /// Streamline has the device.
    generation: Cell<Generation>,
    generating: OnceCell<GenerationFunctions>,
    /// The frame's token from [`Dlss::begin_frame`] until it is presented (null between).
    frame: Cell<*mut c_void>,
    /// DLSS-G's mode as last set.
    mode: Cell<u32>,
    /// The card's optical flow, turned on in the device's features where DLSS-G has its queue.
    optical_flow: Box<UnsafeCell<vk::PhysicalDeviceOpticalFlowFeaturesNV<'static>>>,
    /// Ray Reconstruction's, where it runs on the card and the device was made with what it needs.
    ray_reconstruction: OnceCell<DlssdFunctions>,
    ray_reconstruction_needs_met: Cell<bool>,
    /// Started and not yet shut down.
    running: Arc<AtomicBool>,
    /// What `slInit` was given to look for its plugins in (kept, should it keep the pointers).
    _plugins: Box<[u16]>,
    _plugin_list: Box<[usize; 1]>,
    /// Never let go: the swapchain's functions are Streamline's for as long as the device is.
    _library: ManuallyDrop<Library>,
}

impl Dlss {
    /// Loads Streamline from `path` (its signature checked first) and starts it, with DLSS asked
    /// for, and its frame generation with `generation`: before the Vulkan instance and device are
    /// made, as it must be.
    pub(crate) fn load(path: &Path, generation: bool) -> Result<Dlss, String> {
        verify_signature(path)?;
        let library = Library::open(path)?;
        let init: Init = unsafe { library.function(c"slInit")? };
        let plugins: Box<[u16]> = wide(path.parent().ok_or("Streamline's program has no folder")?);
        let plugin_list = Box::new([plugins.as_ptr() as usize]);
        let dlss = unsafe {
            Dlss {
                shutdown: library.function(c"slShutdown")?,
                is_supported: library.function(c"slIsFeatureSupported")?,
                requirements: library.function(c"slGetFeatureRequirements")?,
                version: library.function(c"slGetFeatureVersion")?,
                set_vulkan_info: library.function(c"slSetVulkanInfo")?,
                get_function: library.function(c"slGetFeatureFunction")?,
                new_frame: library.function(c"slGetNewFrameToken")?,
                set_constants: library.function(c"slSetConstants")?,
                set_tags: library.function(c"slSetTagForFrame")?,
                evaluate: library.function(c"slEvaluateFeature")?,
                free_resources: library.function(c"slFreeResources")?,
                get_device_proc_addr: library.function(c"vkGetDeviceProcAddr")?,
                get_instance_proc_addr: library.function(c"vkGetInstanceProcAddr")?,
                set_feature_loaded: library.function(c"slSetFeatureLoaded").ok(),
                unload_pending: Cell::new(false),
                dlss: OnceCell::new(),
                generation: Cell::new(if generation { Generation::Asked } else { Generation::NotAsked }),
                generating: OnceCell::new(),
                frame: Cell::new(std::ptr::null_mut()),
                mode: Cell::new(DLSSG_OFF),
                optical_flow: Box::new(UnsafeCell::new(vk::PhysicalDeviceOpticalFlowFeaturesNV::default())),
                ray_reconstruction: OnceCell::new(),
                ray_reconstruction_needs_met: Cell::new(false),
                running: Arc::default(),
                _plugins: plugins,
                _plugin_list: plugin_list,
                _library: ManuallyDrop::new(library),
            }
        };
        let preferences = Preferences {
            base: Base::new(PREFERENCES, 1),
            show_console: false,
            log_level: LOG_DEFAULT,
            paths_to_plugins: dlss._plugin_list.as_ptr() as *const *const u16,
            num_paths_to_plugins: 1,
            // No log files: what it says goes through `log`.
            path_to_logs_and_data: std::ptr::null(),
            allocate_callback: std::ptr::null(),
            release_callback: std::ptr::null(),
            log_message_callback: Some(log),
            // Neither optional updates nor downloaded plugins (`eAllowOTA`,
            // `eLoadDownloadedPlugins` left out); the driver's updater runs whatever the flags.
            flags: DISABLE_CL_STATE_TRACKING | USE_MANUAL_HOOKING | USE_FRAME_BASED_RESOURCE_TAGGING,
            features_to_load: if generation { FEATURES_GENERATING.as_ptr() } else { FEATURES.as_ptr() },
            num_features_to_load: if generation { FEATURES_GENERATING.len() } else { FEATURES.len() } as u32,
            application_id: 0,
            engine: ENGINE_CUSTOM,
            engine_version: ENGINE_VERSION.as_ptr(),
            project_id: PROJECT_ID.as_ptr(),
            render_api: RENDER_VULKAN,
        };
        let code = unsafe { init(&preferences, SDK_VERSION) };
        if code != OK {
            // What it loaded before it failed is let go of.
            unsafe { (dlss.shutdown)() };
            return Err(format!("Streamline could not be started: {}", said(code)));
        }
        dlss.running.store(true, Ordering::Relaxed);
        Ok(dlss)
    }

    /// What DLSS needs of Vulkan, as Streamline says.
    fn requirements(&self) -> Result<FeatureRequirements, String> {
        self.requirements_of(FEATURE_DLSS)
    }

    /// What `feature` needs of Vulkan, as Streamline says.
    fn requirements_of(&self, feature: u32) -> Result<FeatureRequirements, String> {
        let mut r: FeatureRequirements = unsafe { std::mem::zeroed() };
        r.base = Base::new(FEATURE_REQUIREMENTS, 2);
        let code = unsafe { (self.requirements)(feature, &mut r) };
        if code != OK {
            return Err(format!("{} did not load: {}", feature_name(feature), said(code)));
        }
        if r.flags & VULKAN_SUPPORTED == 0 {
            return Err(format!("this {} has no Vulkan path", feature_name(feature)));
        }
        Ok(r)
    }

    /// Frame generation cannot be had, for `reason` (said): its plugins are let go of, so that
    /// they hook nothing, once Streamline has the device (which it wants for that first).
    fn give_up_generation(&self, reason: &str) {
        eprintln!("[render] DLSS frame generation: {reason}: shown without it");
        self.generation.set(Generation::Unavailable);
        self.unload_pending.set(true);
        if self.dlss.get().is_some() {
            self.unload_given_up();
        }
    }

    /// Lets go of frame generation's plugins, given up before, with the device Streamline's.
    fn unload_given_up(&self) {
        if !self.unload_pending.replace(false) {
            return;
        }
        let Some(set_loaded) = self.set_feature_loaded else { return };
        for feature in GENERATION {
            let code = unsafe { set_loaded(feature, false) };
            if code != OK {
                eprintln!("[render] Streamline did not let go of {}: {}", feature_name(feature), said(code));
            }
        }
    }

    /// The instance extensions DLSS needs (and Ray Reconstruction's, where it loaded, and frame
    /// generation's, where asked for), and the least Vulkan version.
    pub(crate) fn instance_needs(&self) -> Result<(Vec<*const c_char>, u32), String> {
        let r = self.requirements()?;
        let mut names = unsafe { names_of(r.vk_instance_extensions, r.vk_num_instance_extensions) };
        if let Ok(r) = self.requirements_of(FEATURE_DLSS_RR) {
            add_new(&mut names, unsafe { names_of(r.vk_instance_extensions, r.vk_num_instance_extensions) });
        }
        if self.generation.get() == Generation::Asked {
            match GENERATION.iter().map(|&f| self.requirements_of(f)).collect::<Result<Vec<_>, _>>() {
                Ok(all) => {
                    for r in all {
                        names.extend(unsafe { names_of(r.vk_instance_extensions, r.vk_num_instance_extensions) });
                    }
                }
                Err(e) => self.give_up_generation(&e),
            }
        }
        Ok((names, vk::API_VERSION_1_3))
    }

    /// The queues frame generation asks for beside the game's, where it was asked for and can
    /// be had on `physical` (whose queue families are `families`): looked into here, before the
    /// device is made, with all it needs of the card (its extensions and features); where it
    /// cannot, it is let go of (said why) and none are asked for.
    pub(crate) fn queues_wanted(&self, instance: &ash::Instance, physical: vk::PhysicalDevice, families: &[vk::QueueFamilyProperties]) -> KitQueues {
        if self.generation.get() != Generation::Asked {
            return KitQueues::default();
        }
        match self.look_into_generation(instance, physical, families) {
            Ok(queues) => queues,
            Err(reason) => {
                self.give_up_generation(&reason);
                KitQueues::default()
            }
        }
    }

    fn look_into_generation(&self, instance: &ash::Instance, physical: vk::PhysicalDevice, families: &[vk::QueueFamilyProperties]) -> Result<KitQueues, String> {
        let adapter = AdapterInfo {
            base: Base::new(ADAPTER_INFO, 1),
            device_luid: std::ptr::null_mut(),
            device_luid_size: 0,
            vk_physical_device: physical.as_raw() as *mut c_void,
        };
        let mut queues = KitQueues::default();
        let mut optical_flow_queues = 0;
        let exts = unsafe { instance.enumerate_device_extension_properties(physical) }.map_err(|e| format!("the card's extensions could not be listed ({e})"))?;
        let has = |name: &CStr| exts.iter().any(|e| unsafe { CStr::from_ptr(e.extension_name.as_ptr()) } == name);
        let mut has12 = vk::PhysicalDeviceVulkan12Features::default();
        let mut has13 = vk::PhysicalDeviceVulkan13Features::default();
        let mut has_flow = vk::PhysicalDeviceOpticalFlowFeaturesNV::default();
        let mut query = vk::PhysicalDeviceFeatures2::default().push_next(&mut has12).push_next(&mut has13);
        if has(OPTICAL_FLOW) {
            query = query.push_next(&mut has_flow);
        }
        unsafe { instance.get_physical_device_features2(physical, &mut query) };
        for feature in GENERATION {
            let code = unsafe { (self.is_supported)(feature, &adapter) };
            if code != OK {
                return Err(format!("{} cannot run on this graphics card: {}", feature_name(feature), said(code)));
            }
            let r = self.requirements_of(feature)?;
            for name in unsafe { names_of(r.vk_device_extensions, r.vk_num_device_extensions) } {
                let name = unsafe { CStr::from_ptr(name) };
                if !has(name) {
                    return Err(format!("{} needs the Vulkan extension {}, which this graphics card lacks", feature_name(feature), name.to_string_lossy()));
                }
            }
            let lacking = |name: &String| feature12(&mut has12.clone(), name).is_none_or(|on| *on != vk::TRUE);
            if let Some(name) = unsafe { texts_of(r.vk_features12, r.vk_num_features12) }.iter().find(|n| lacking(n)) {
                return Err(format!("{} needs the Vulkan feature {name}, which this graphics card lacks", feature_name(feature)));
            }
            let lacking = |name: &String| feature13(&mut has13.clone(), name).is_none_or(|on| *on != vk::TRUE);
            if let Some(name) = unsafe { texts_of(r.vk_features13, r.vk_num_features13) }.iter().find(|n| lacking(n)) {
                return Err(format!("{} needs the Vulkan feature {name}, which this graphics card lacks", feature_name(feature)));
            }
            queues.graphics += r.vk_num_graphics_queues_required;
            queues.compute += r.vk_num_compute_queues_required;
            optical_flow_queues += r.vk_num_optical_flow_queues_required;
        }
        // The card's own optical flow, on the first queue of the first family that has it.
        let flow_family = families.iter().position(|f| f.queue_flags.contains(vk::QueueFlags::OPTICAL_FLOW_NV));
        let native = has_flow.optical_flow == vk::TRUE && has13.synchronization2 == vk::TRUE;
        queues.optical_flow = match (flow_family, native, optical_flow_queues) {
            (Some(f), true, 1..) => Some((f as u32, optical_flow_queues)),
            _ => None,
        };
        self.generation.set(Generation::Wanted { optical_flow: queues.optical_flow.map(|(f, _)| f) });
        Ok(queues)
    }

    /// Frame generation is to be had: its Reflex is Streamline's, in place of the game's own.
    pub(crate) fn does_latency(&self) -> bool {
        matches!(self.generation.get(), Generation::Wanted { .. })
    }

    /// The device extensions DLSS needs, if it runs on `physical`; `features` (a chain of feature
    /// structures from a `VkPhysicalDeviceFeatures2`, holding Vulkan 1.2's and 1.3's) has the
    /// Vulkan 1.2 and 1.3 features it needs turned on, each checked against the card's.
    pub(crate) fn device_needs(&self, instance: &ash::Instance, physical: vk::PhysicalDevice, features: &mut *mut c_void) -> Result<Vec<*const c_char>, String> {
        let adapter = AdapterInfo {
            base: Base::new(ADAPTER_INFO, 1),
            device_luid: std::ptr::null_mut(),
            device_luid_size: 0,
            vk_physical_device: physical.as_raw() as *mut c_void,
        };
        let code = unsafe { (self.is_supported)(FEATURE_DLSS, &adapter) };
        if code != OK {
            return Err(format!("DLSS cannot run on this graphics card: {}", said(code)));
        }
        let r = self.requirements()?;
        let queues = r.vk_num_graphics_queues_required + r.vk_num_compute_queues_required + r.vk_num_optical_flow_queues_required;
        if queues > 0 {
            return Err(format!("DLSS asks for {queues} queues of its own, which the game does not make"));
        }
        let mut has12 = vk::PhysicalDeviceVulkan12Features::default();
        let mut has13 = vk::PhysicalDeviceVulkan13Features::default();
        let mut query = vk::PhysicalDeviceFeatures2::default().push_next(&mut has12).push_next(&mut has13);
        unsafe { instance.get_physical_device_features2(physical, &mut query) };
        // The device's own feature structures, in the chain.
        let (mut on12, mut on13) = (std::ptr::null_mut::<vk::PhysicalDeviceVulkan12Features>(), std::ptr::null_mut::<vk::PhysicalDeviceVulkan13Features>());
        let mut link = *features as *mut vk::BaseOutStructure;
        while !link.is_null() {
            match unsafe { (*link).s_type } {
                vk::StructureType::PHYSICAL_DEVICE_VULKAN_1_2_FEATURES => on12 = link.cast(),
                vk::StructureType::PHYSICAL_DEVICE_VULKAN_1_3_FEATURES => on13 = link.cast(),
                _ => {}
            }
            link = unsafe { (*link).p_next };
        }
        let (Some(on12), Some(on13)) = (unsafe { on12.as_mut() }, unsafe { on13.as_mut() }) else {
            return Err("the device's features have no Vulkan 1.2 and 1.3 structures to add to".into());
        };
        turn_on(&r, "DLSS", (&mut has12, &mut has13), (on12, on13))?;
        // DLSS makes private data slots without saying so.
        on13.private_data |= has13.private_data;
        let mut names = unsafe { names_of(r.vk_device_extensions, r.vk_num_device_extensions) };
        // Ray Reconstruction, where its plugin loaded and runs on this card: what it needs too,
        // where the card has it all, else it is left out (and DLSS goes on without it).
        let rr = (|| {
            let code = unsafe { (self.is_supported)(FEATURE_DLSS_RR, &adapter) };
            if code != OK {
                return Err(format!("it cannot run on this graphics card: {}", said(code)));
            }
            let r = self.requirements_of(FEATURE_DLSS_RR)?;
            let queues = r.vk_num_graphics_queues_required + r.vk_num_compute_queues_required + r.vk_num_optical_flow_queues_required;
            if queues > 0 {
                return Err(format!("it asks for {queues} queues of its own, which the game does not make"));
            }
            let wanted = unsafe { names_of(r.vk_device_extensions, r.vk_num_device_extensions) };
            let has = unsafe { instance.enumerate_device_extension_properties(physical) }.map_err(|e| format!("the card's extensions: {e}"))?;
            let missing: Vec<String> = wanted
                .iter()
                .map(|&n| unsafe { CStr::from_ptr(n) })
                .filter(|&n| n != c"VK_EXT_buffer_device_address" && !has.iter().any(|e| e.extension_name_as_c_str() == Ok(n)))
                .map(|n| n.to_string_lossy().into_owned())
                .collect();
            if !missing.is_empty() {
                return Err(format!("it needs {}, which this graphics card lacks", missing.join(", ")));
            }
            turn_on(&r, "it", (&mut has12, &mut has13), (&mut *on12, &mut *on13))?;
            Ok(wanted)
        })();
        match rr {
            Ok(wanted) => {
                add_new(&mut names, wanted);
                self.ray_reconstruction_needs_met.set(true);
            }
            Err(e) => eprintln!("[render] DLSS Ray Reconstruction is not offered: {e}"),
        }
        // Frame generation's, all of which the card has (looked into in `queues_wanted`).
        if let Generation::Wanted { optical_flow } = self.generation.get() {
            for feature in GENERATION {
                let r = self.requirements_of(feature)?;
                names.extend(unsafe { names_of(r.vk_device_extensions, r.vk_num_device_extensions) });
                for name in unsafe { texts_of(r.vk_features12, r.vk_num_features12) } {
                    if let Some(on) = feature12(on12, &name) {
                        *on = vk::TRUE;
                    }
                }
                for name in unsafe { texts_of(r.vk_features13, r.vk_num_features13) } {
                    if let Some(on) = feature13(on13, &name) {
                        *on = vk::TRUE;
                    }
                }
            }
            if optical_flow.is_some() {
                // The card's optical flow, put in front of the chain (kept here, which the
                // device outlives no use of: it is read as the device is made).
                let flow = self.optical_flow.get();
                unsafe {
                    (*flow).optical_flow = vk::TRUE;
                    (*flow).p_next = *features;
                }
                *features = flow.cast();
                names.push(OPTICAL_FLOW.as_ptr());
                on13.synchronization2 = vk::TRUE;
            }
        }
        // NGX lists both buffer device address extensions, which a device may not have together;
        // Vulkan 1.2's own feature (asked for above) stands for both.
        Ok(names.into_iter().filter(|&n| unsafe { CStr::from_ptr(n) } != c"VK_EXT_buffer_device_address").collect())
    }

    /// Tells Streamline of the device made with what DLSS needs (the game's one queue is of
    /// `family`; frame generation's are at `places`, None where they could not be made), and
    /// takes DLSS's own functions, and frame generation's, which it has from then on.
    pub(crate) fn device_made(&self, instance: vk::Instance, physical: vk::PhysicalDevice, device: vk::Device, family: u32, places: Option<&KitQueuePlaces>) -> Result<(), String> {
        if places.is_none() && self.does_latency() {
            // (Its Reflex stays Streamline's: the device has none of the game's.)
            self.give_up_generation("the graphics card has too few queues for it");
        }
        // Where queues of Streamline's own begin: after the game's (DLSS asks for none, checked
        // in `device_needs`).
        let places = places.copied().unwrap_or(KitQueuePlaces { graphics: (family, 1), compute: (family, 1), optical_flow: None });
        let optical_flow = match self.generation.get() {
            Generation::Wanted { optical_flow: Some(f) } if places.optical_flow == Some(f) => Some(f),
            _ => None,
        };
        let info = VulkanInfo {
            base: Base::new(VULKAN_INFO, 3),
            device,
            instance,
            physical_device: physical,
            compute_queue_index: places.compute.1,
            compute_queue_family: places.compute.0,
            graphics_queue_index: places.graphics.1,
            graphics_queue_family: places.graphics.0,
            optical_flow_queue_index: 0,
            optical_flow_queue_family: optical_flow.unwrap_or(0),
            use_native_optical_flow_mode: optical_flow.is_some(),
            compute_queue_create_flags: 0,
            graphics_queue_create_flags: 0,
            optical_flow_queue_create_flags: 0,
        };
        let code = unsafe { (self.set_vulkan_info)(&info) };
        if code != OK {
            return Err(format!("Streamline could not take the device: {}", said(code)));
        }
        let function = |feature: u32, name: &CStr| -> Result<*mut c_void, String> {
            let mut f = std::ptr::null_mut();
            let code = unsafe { (self.get_function)(feature, name.as_ptr(), &mut f) };
            if code != OK || f.is_null() {
                return Err(format!("{} has no {}: {}", feature_name(feature), name.to_string_lossy(), said(code)));
            }
            Ok(f)
        };
        let optimal = function(FEATURE_DLSS, c"slDLSSGetOptimalSettings")?;
        let set = function(FEATURE_DLSS, c"slDLSSSetOptions")?;
        let functions = unsafe {
            DlssFunctions {
                optimal_settings: std::mem::transmute::<*mut c_void, DlssGetOptimalSettings>(optimal),
                set_options: std::mem::transmute::<*mut c_void, DlssSetOptions>(set),
            }
        };
        let _ = self.dlss.set(functions);
        if self.ray_reconstruction_needs_met.get() {
            let optimal = function(FEATURE_DLSS_RR, c"slDLSSDGetOptimalSettings");
            let set = function(FEATURE_DLSS_RR, c"slDLSSDSetOptions");
            match (optimal, set) {
                (Ok(optimal), Ok(set)) => {
                    let functions = unsafe {
                        DlssdFunctions {
                            optimal_settings: std::mem::transmute::<*mut c_void, DlssdGetOptimalSettings>(optimal),
                            set_options: std::mem::transmute::<*mut c_void, DlssdSetOptions>(set),
                        }
                    };
                    let _ = self.ray_reconstruction.set(functions);
                    eprintln!("[render] DLSS Ray Reconstruction is offered ({})", self.versions(FEATURE_DLSS_RR));
                }
                (Err(e), _) | (_, Err(e)) => eprintln!("[render] DLSS Ray Reconstruction is not offered: {e}"),
            }
        }
        self.unload_given_up();
        if let Generation::Wanted { .. } = self.generation.get() {
            match self.generation_functions() {
                Ok(functions) => {
                    let _ = self.generating.set(functions);
                    let how = if optical_flow.is_some() { "the card's optical flow" } else { "optical flow in interop mode" };
                    eprintln!("[render] DLSS frame generation is ready ({how})");
                }
                Err(e) => self.give_up_generation(&e),
            }
        }
        Ok(())
    }

    /// DLSS-G's, Reflex's and PCL's functions, from Streamline once it has the device.
    fn generation_functions(&self) -> Result<GenerationFunctions, String> {
        let function = |feature: u32, name: &CStr| -> Result<*mut c_void, String> {
            let mut f = std::ptr::null_mut();
            let code = unsafe { (self.get_function)(feature, name.as_ptr(), &mut f) };
            if code != OK || f.is_null() {
                return Err(format!("{} has no {}: {}", feature_name(feature), name.to_string_lossy(), said(code)));
            }
            Ok(f)
        };
        let set_options = function(FEATURE_DLSS_G, c"slDLSSGSetOptions")?;
        let get_state = function(FEATURE_DLSS_G, c"slDLSSGGetState")?;
        let reflex_sleep = function(FEATURE_REFLEX, c"slReflexSleep")?;
        let reflex_options = function(FEATURE_REFLEX, c"slReflexSetOptions")?;
        let marker = function(FEATURE_PCL, c"slPCLSetMarker")?;
        Ok(unsafe {
            GenerationFunctions {
                set_options: std::mem::transmute::<*mut c_void, DlssgSetOptions>(set_options),
                get_state: std::mem::transmute::<*mut c_void, DlssgGetState>(get_state),
                reflex_sleep: std::mem::transmute::<*mut c_void, ReflexSleep>(reflex_sleep),
                reflex_options: std::mem::transmute::<*mut c_void, ReflexSetOptions>(reflex_options),
                marker: std::mem::transmute::<*mut c_void, PclSetMarker>(marker),
            }
        })
    }

    /// Frame generation is at hand, with Streamline's Reflex (its functions were given).
    pub(crate) fn generating(&self) -> bool {
        self.generating.get().is_some()
    }

    /// Streamline's `vkGetInstanceProcAddr`, with frame generation at hand: the window's surface
    /// is made through it, so that DLSS-G knows the window.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn surface_proc_addr(&self) -> Option<vk::PFN_vkGetInstanceProcAddr> {
        self.generating().then_some(self.get_instance_proc_addr)
    }

    /// Lets go of DLSS-G for good (its swapchain could not be made): the next swapchain is made
    /// without its hooks. Streamline's Reflex stays.
    pub(crate) fn unload_generation(&self) {
        if let Some(set_loaded) = self.set_feature_loaded {
            let code = unsafe { set_loaded(FEATURE_DLSS_G, false) };
            if code != OK {
                eprintln!("[render] Streamline did not let go of DLSS frame generation: {}", said(code));
            }
        }
    }

    /// Starts a frame to be presented, with frame generation: its token from Streamline (which
    /// what is said of the frame is said with, up to its present) and Reflex's wait until it
    /// should start, so that none waits in a queue. Nothing without frame generation.
    pub(crate) fn begin_frame(&self) {
        let Some(f) = self.generating.get() else { return };
        let mut token = std::ptr::null_mut();
        // Streamline counts the frames itself.
        if unsafe { (self.new_frame)(&mut token, std::ptr::null()) } != OK {
            token = std::ptr::null_mut();
        }
        self.frame.set(token);
        if !token.is_null() {
            unsafe { (f.reflex_sleep)(token) };
        }
    }

    /// Tells Reflex where in the frame of [`Dlss::begin_frame`] the game is; at its present's
    /// end, that frame is over.
    pub(crate) fn mark(&self, marker: Marker) {
        let (Some(f), token) = (self.generating.get(), self.frame.get()) else { return };
        if !token.is_null() {
            unsafe { (f.marker)(marker as u32, token) };
        }
        if marker == Marker::PresentEnd {
            self.frame.set(std::ptr::null_mut());
        }
    }

    /// Reflex Low Latency, `boost`ed or not: always on with frame generation, which needs it.
    pub(crate) fn set_reflex(&self, boost: bool) {
        let Some(f) = self.generating.get() else { return };
        let options = ReflexOptions {
            base: Base::new(REFLEX_OPTIONS, 1),
            mode: if boost { REFLEX_LOW_LATENCY_WITH_BOOST } else { REFLEX_LOW_LATENCY },
            frame_limit_us: 0,
            use_markers_to_optimize: false,
            virtual_key: 0,
            id_thread: 0,
        };
        let code = unsafe { (f.reflex_options)(&options) };
        if code != OK {
            eprintln!("[render] Streamline's Reflex could not be set: {}", said(code));
        }
    }

    /// Sets DLSS-G to generate a picture before the one about to be presented (`on`) or not,
    /// from that present on, where it was not set so already.
    pub(crate) fn set_generation(&self, on: bool) -> Result<(), String> {
        let Some(f) = self.generating.get() else { return Ok(()) };
        let mode = if on { DLSSG_ON } else { DLSSG_OFF };
        if self.mode.get() == mode {
            return Ok(());
        }
        let code = unsafe { (f.set_options)(&ViewportHandle::new(0), &DlssgOptions::new(mode)) };
        if code != OK {
            return Err(format!("DLSS frame generation could not be turned {}: {}", if on { "on" } else { "off" }, said(code)));
        }
        self.mode.set(mode);
        Ok(())
    }

    /// The pictures DLSS-G presented since it was last asked (two a frame where it made one
    /// before each), and why it made none where that passes (see [`Generated`]); or why it
    /// cannot generate them at all (its state unknown, the HDR picture's kind, the swapchain).
    pub(crate) fn generation_state(&self) -> Result<Generated, String> {
        let Some(f) = self.generating.get() else { return Ok(Generated { pictures: 1, passing: None }) };
        let mut state: DlssgState = unsafe { std::mem::zeroed() };
        state.base = Base::new(DLSSG_STATE, 4);
        let code = unsafe { (f.get_state)(&ViewportHandle::new(0), &mut state, std::ptr::null()) };
        if code != OK {
            return Err(format!("DLSS frame generation's state is unknown: {}", said(code)));
        }
        if state.status & LASTING != 0 {
            return Err(status_text(state.status, state.min_width_or_height));
        }
        let passing = (state.status != 0).then(|| status_text(state.status, state.min_width_or_height));
        Ok(Generated { pictures: state.num_frames_actually_presented, passing })
    }

    /// Tags the part of the swapchain's picture the game's picture is shown at (`rect`: left,
    /// top, width, height) for the frame of [`Dlss::begin_frame`], recorded into `cmd`: DLSS-G
    /// generates only there, from the depth and motion vectors DLSS was given for it.
    pub(crate) fn tag_shown(&self, cmd: vk::CommandBuffer, rect: (i32, i32, i32, i32)) -> Result<(), String> {
        let token = self.frame.get();
        if token.is_null() {
            return Err("no frame begun for DLSS frame generation".into());
        }
        let (left, top, width, height) = rect;
        let tag = ResourceTag {
            base: Base::new(RESOURCE_TAG, 1),
            resource: std::ptr::null(),
            kind: BACKBUFFER,
            lifecycle: ONLY_VALID_NOW,
            extent: Extent { top: top.max(0) as u32, left: left.max(0) as u32, width: width.max(0) as u32, height: height.max(0) as u32 },
        };
        let code = unsafe { (self.set_tags)(token, &ViewportHandle::new(0), &tag, 1, cmd.as_raw() as *mut c_void) };
        if code != OK {
            return Err(format!("Streamline did not take where the picture is shown: {}", said(code)));
        }
        Ok(())
    }

    /// Whether DLSS Ray Reconstruction can denoise the path tracer's light (see [`Dlss::fit`]).
    pub(crate) fn has_ray_reconstruction(&self) -> bool {
        self.ray_reconstruction.get().is_some()
    }

    /// Streamline's `vkGetDeviceProcAddr`: the swapchain's functions are taken through it.
    pub(crate) fn device_proc_addr(&self) -> vk::PFN_vkGetDeviceProcAddr {
        self.get_device_proc_addr
    }

    /// Its version and `feature`'s (NGX's), as "Streamline a.b.c, DLSS x.y.z".
    fn versions(&self, feature: u32) -> String {
        let mut v = FeatureVersion { base: Base::new(FEATURE_VERSION, 1), sl: Version::default(), ngx: Version::default() };
        match unsafe { (self.version)(feature, &mut v) } {
            // (NGX's is known once the feature is made.)
            OK if v.ngx.major == 0 => format!("Streamline {}", v.sl.text()),
            OK => format!("Streamline {}, {} {}", v.sl.text(), feature_name(feature), v.ngx.text()),
            code => format!("versions unknown: {}", said(code)),
        }
    }

    /// An upscaler of its own (a viewport of Streamline's).
    pub(crate) fn context(&self) -> Context {
        Context { viewport: 0, ready: None }
    }

    /// Readies `context` for pictures drawn at `input` and shown at `output`: the mode whose
    /// range of sizes takes it, of DLSS's upscaler, or with `denoise` of Ray Reconstruction (the
    /// picture's light denoised as it is upscaled, by the guides of [`Frame::guides`]). Nothing
    /// is done when it is ready for these already; else it was let go of ([`Dlss::free`]).
    pub(crate) fn fit(&self, context: &mut Context, input: vk::Extent2D, output: vk::Extent2D, denoise: bool) -> Result<(), String> {
        if context.ready == Some((input, output, denoise)) {
            return Ok(());
        }
        context.ready = None;
        let feature = if denoise { FEATURE_DLSS_RR } else { FEATURE_DLSS };
        let what = feature_name(feature);
        let ratio = (output.width as f32 / input.width.max(1) as f32).max(output.height as f32 / input.height.max(1) as f32);
        let mode = mode_for(ratio, input == output).ok_or_else(|| format!("{what} takes pictures at most 3x smaller than shown, not {ratio:.2}x"))?;
        let mut optimal = DlssOptimalSettingsOut { base: Base::new(DLSS_OPTIMAL_SETTINGS, 1), settings: DlssOptimalSettings::default() };
        let viewport = ViewportHandle::new(context.viewport);
        // Its options, and what sizes their mode takes.
        let set_options: Box<dyn Fn() -> i32> = if denoise {
            let f = self.ray_reconstruction.get().ok_or("DLSS Ray Reconstruction did not load")?;
            let options = DlssdOptions::new(mode, output);
            optimal.base = Base::new(DLSSD_OPTIMAL_SETTINGS, 1);
            let code = unsafe { (f.optimal_settings)(&options, &mut optimal) };
            if code != OK {
                return Err(format!("{what} has no {} mode for {}x{}: {}", mode_name(mode), output.width, output.height, said(code)));
            }
            let set = f.set_options;
            Box::new(move || unsafe { set(&viewport, &options) })
        } else {
            let f = self.dlss.get().ok_or("DLSS was not given the device")?;
            let options = DlssOptions::new(mode, output);
            let code = unsafe { (f.optimal_settings)(&options, &mut optimal) };
            if code != OK {
                return Err(format!("{what} has no {} mode for {}x{}: {}", mode_name(mode), output.width, output.height, said(code)));
            }
            let set = f.set_options;
            Box::new(move || unsafe { set(&viewport, &options) })
        };
        let s = &optimal.settings;
        if !takes(s, input) {
            return Err(format!(
                "{what}'s {} mode takes {}x{} to {}x{} for {}x{}, not {}x{}",
                mode_name(mode),
                s.render_width_min,
                s.render_height_min,
                s.render_width_max,
                s.render_height_max,
                output.width,
                output.height,
                input.width,
                input.height
            ));
        }
        let code = set_options();
        if code != OK {
            return Err(format!("{what} could not be set to {}: {}", mode_name(mode), said(code)));
        }
        eprintln!(
            "[render] {what} ({}): {} mode, {}x{} drawn, {}x{} shown",
            self.versions(feature),
            mode_name(mode),
            input.width,
            input.height,
            output.width,
            output.height
        );
        context.ready = Some((input, output, denoise));
        Ok(())
    }

    /// Records the upscaling of one picture into `cmd`: the inputs in `SHADER_READ_ONLY_OPTIMAL`,
    /// the output in `GENERAL`, and left so (Streamline moves them to what DLSS wants and back).
    pub(crate) fn evaluate(&self, context: &Context, cmd: vk::CommandBuffer, frame: &Frame) -> Result<(), String> {
        let Some((input, output, denoise)) = context.ready else { return Err("DLSS is not readied".into()) };
        let guides = match (denoise, &frame.guides) {
            (true, None) => return Err("DLSS Ray Reconstruction was given no guides".into()),
            (true, guides) => guides.as_ref(),
            (false, _) => None,
        };
        // The frame begun for frame generation's present, or one of its own (Streamline counts
        // the frames itself).
        let mut token = self.frame.get();
        if token.is_null() {
            let code = unsafe { (self.new_frame)(&mut token, std::ptr::null()) };
            if code != OK || token.is_null() {
                return Err(format!("no frame from Streamline: {}", said(code)));
            }
        }
        let viewport = ViewportHandle::new(context.viewport);
        let constants = constants(frame, input);
        let code = unsafe { (self.set_constants)(&constants, token, &viewport) };
        if code != OK {
            return Err(format!("Streamline did not take the frame's constants: {}", said(code)));
        }
        let read = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
        let mut resources = vec![
            (frame.color.resource(read), SCALING_INPUT_COLOR, Extent::of(input)),
            (frame.output.resource(vk::ImageLayout::GENERAL), SCALING_OUTPUT_COLOR, Extent::of(output)),
            (frame.depth.resource(read), DEPTH, Extent::of(input)),
            (frame.motion.resource(read), MOTION_VECTORS, Extent::of(input)),
            (frame.reactive.resource(read), BIAS_CURRENT_COLOR_HINT, Extent::of(input)),
        ];
        if let Some(exposure) = &frame.exposure {
            resources.push((exposure.resource(read), EXPOSURE, Extent::of(vk::Extent2D { width: 1, height: 1 })));
        }
        // With frame generation, DLSS-G reads the depth and motion vectors again as the picture
        // is presented, when they are no longer as tagged (moved on to be copied from, and drawn
        // over by a later frame): Streamline copies them now.
        let lifecycle = |kind: u32| match (self.generating(), kind) {
            (true, DEPTH | MOTION_VECTORS) => ONLY_VALID_NOW,
            _ => VALID_UNTIL_PRESENT,
        };
        if let Some(g) = guides {
            let at = Extent { top: g.at.y.max(0) as u32, left: g.at.x.max(0) as u32, width: input.width, height: input.height };
            let general = vk::ImageLayout::GENERAL;
            resources.push((g.albedo.resource(general), ALBEDO, at));
            resources.push((g.specular_albedo.resource(general), SPECULAR_ALBEDO, at));
            resources.push((g.normal_roughness.resource(general), NORMAL_ROUGHNESS, at));
        }
        let tags: Vec<ResourceTag> = resources
            .iter()
            .map(|(resource, kind, extent)| ResourceTag {
                base: Base::new(RESOURCE_TAG, 1),
                resource,
                kind: *kind,
                lifecycle: lifecycle(*kind),
                extent: *extent,
            })
            .collect();
        let raw = cmd.as_raw() as *mut c_void;
        let code = unsafe { (self.set_tags)(token, &viewport, tags.as_ptr(), tags.len() as u32, raw) };
        if code != OK {
            return Err(format!("Streamline did not take the pictures: {}", said(code)));
        }
        let inputs = [&viewport.base as *const Base];
        let feature = if denoise { FEATURE_DLSS_RR } else { FEATURE_DLSS };
        let code = unsafe { (self.evaluate)(feature, token, inputs.as_ptr(), inputs.len() as u32, raw) };
        if code != OK {
            return Err(format!("{} could not upscale: {}", feature_name(feature), said(code)));
        }
        Ok(())
    }

    /// Lets go of what DLSS made for `context` (it is readied again with [`Dlss::fit`]), with
    /// the GPU done with it.
    pub(crate) fn free(&self, context: &mut Context) {
        if let Some((_, _, denoise)) = context.ready.take() {
            if self.running.load(Ordering::Relaxed) {
                let viewport = ViewportHandle::new(context.viewport);
                unsafe { (self.free_resources)(if denoise { FEATURE_DLSS_RR } else { FEATURE_DLSS }, &viewport) };
            }
        }
    }

    /// Whether it runs, for who calls Vulkan through it.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn running(&self) -> Arc<AtomicBool> {
        self.running.clone()
    }

    /// Shuts Streamline down: with the swapchain gone, before the device is (said once).
    pub(crate) fn shut_down(&self) {
        if self.running.swap(false, Ordering::Relaxed) {
            let code = unsafe { (self.shutdown)() };
            if code != OK {
                eprintln!("[render] Streamline did not shut down cleanly: {}", said(code));
            }
        }
    }
}

impl Drop for Dlss {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// The DLSS mode whose range of sizes takes a picture drawn `ratio` times smaller than it is
/// shown (DLSS's own ratios: 1.5, 1.72, 2 and 3), or none past the largest.
fn mode_for(ratio: f32, same_size: bool) -> Option<u32> {
    let slack = 0.01;
    Some(match ratio {
        _ if same_size => DLAA,
        r if r <= 1.5 + slack => MAX_QUALITY,
        r if r <= 1.72 + slack => BALANCED,
        r if r <= 2.0 + slack => MAX_PERFORMANCE,
        r if r <= 3.0 + slack => ULTRA_PERFORMANCE,
        _ => return None,
    })
}

fn mode_name(mode: u32) -> &'static str {
    match mode {
        DLAA => "DLAA",
        MAX_QUALITY => "Quality",
        BALANCED => "Balanced",
        MAX_PERFORMANCE => "Performance",
        ULTRA_PERFORMANCE => "Ultra performance",
        _ => "other",
    }
}

/// Whether a mode whose settings are `s` takes pictures drawn at `input`: within its range of
/// sizes, or its one size where it gives no range.
fn takes(s: &DlssOptimalSettings, input: vk::Extent2D) -> bool {
    if s.render_width_max == 0 || s.render_height_max == 0 {
        return input.width == s.optimal_render_width && input.height == s.optimal_render_height;
    }
    (s.render_width_min..=s.render_width_max).contains(&input.width) && (s.render_height_min..=s.render_height_max).contains(&input.height)
}

/// The frame's constants: the jitter and motion as the game has them (motion in pixels, scaled
/// to -1..1 by the size drawn), depth 0 near to 1 far, the camera's motion in the motion vectors,
/// which are not jittered. The camera's matrices are from its projection, in Streamline's
/// convention (row vectors times the matrix, `sl_consts.h`): DLSS reads the clip-to-previous-clip
/// ones only where the motion vectors lack the camera's motion, which ours have; they are given
/// as nothing moving.
fn constants(frame: &Frame, input: vk::Extent2D) -> Constants {
    let camera = frame.camera;
    let aspect = input.width.max(1) as f32 / input.height.max(1) as f32;
    let (view_to_clip, clip_to_view) = projection(camera.fov_y, aspect, camera.near, camera.far);
    Constants {
        base: Base::new(CONSTANTS, 2),
        camera_view_to_clip: view_to_clip,
        clip_to_camera_view: clip_to_view,
        clip_to_lens_clip: IDENTITY,
        clip_to_prev_clip: IDENTITY,
        prev_clip_to_clip: IDENTITY,
        jitter_offset: frame.jitter,
        mvec_scale: [1.0 / input.width.max(1) as f32, 1.0 / input.height.max(1) as f32],
        camera_pinhole_offset: [0.0, 0.0],
        camera_pos: [0.0, 0.0, 0.0],
        camera_up: [0.0, 1.0, 0.0],
        camera_right: [1.0, 0.0, 0.0],
        camera_fwd: [0.0, 0.0, -1.0],
        camera_near: camera.near,
        camera_far: camera.far,
        camera_fov: camera.fov_y,
        camera_aspect_ratio: aspect,
        motion_vectors_invalid_value: INVALID_FLOAT,
        depth_inverted: FALSE,
        camera_motion_included: TRUE,
        motion_vectors_3d: FALSE,
        reset: if frame.reset { TRUE } else { FALSE },
        orthographic_projection: FALSE,
        motion_vectors_dilated: FALSE,
        motion_vectors_jittered: FALSE,
        min_relative_linear_depth_object_separation: 40.0,
    }
}

const IDENTITY: Float4x4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// A perspective projection (looking down -z, depth 0 near to 1 far) and its inverse, as
/// Streamline takes them: a row vector times the matrix (the translation in the last row).
fn projection(fov_y: f32, aspect: f32, near: f32, far: f32) -> (Float4x4, Float4x4) {
    let y = 1.0 / (fov_y * 0.5).tan();
    let x = y / aspect;
    let a = far / (near - far);
    let b = near * far / (near - far);
    let forward = [[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, a, -1.0], [0.0, 0.0, b, 0.0]];
    let inverse = [[1.0 / x, 0.0, 0.0, 0.0], [0.0, 1.0 / y, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / b], [0.0, 0.0, -1.0, a / b]];
    (forward, inverse)
}

/// Turns on in `on` (Vulkan 1.2's and 1.3's features, in the device's chain) the features `r`
/// names, where the card has them all (`has`): else none, and the first it lacks is said.
fn turn_on(
    r: &FeatureRequirements,
    what: &str,
    has: (&mut vk::PhysicalDeviceVulkan12Features, &mut vk::PhysicalDeviceVulkan13Features),
    on: (&mut vk::PhysicalDeviceVulkan12Features, &mut vk::PhysicalDeviceVulkan13Features),
) -> Result<(), String> {
    let (has12, has13) = has;
    let (on12, on13) = on;
    let names12 = unsafe { texts_of(r.vk_features12, r.vk_num_features12) };
    let names13 = unsafe { texts_of(r.vk_features13, r.vk_num_features13) };
    let lacks = |name: &str| format!("{what} needs the Vulkan feature {name}, which this graphics card lacks");
    for name in &names12 {
        if feature12(has12, name).map(|f| *f) != Some(vk::TRUE) || feature12(on12, name).is_none() {
            return Err(lacks(name));
        }
    }
    for name in &names13 {
        if feature13(has13, name).map(|f| *f) != Some(vk::TRUE) || feature13(on13, name).is_none() {
            return Err(lacks(name));
        }
    }
    for name in &names12 {
        if let Some(on) = feature12(on12, name) {
            *on = vk::TRUE;
        }
    }
    for name in &names13 {
        if let Some(on) = feature13(on13, name) {
            *on = vk::TRUE;
        }
    }
    Ok(())
}

/// `names` with those of `more` it lacks added.
fn add_new(names: &mut Vec<*const c_char>, more: Vec<*const c_char>) {
    for n in more {
        if !names.iter().any(|&m| unsafe { CStr::from_ptr(m) == CStr::from_ptr(n) }) {
            names.push(n);
        }
    }
}

/// Names Streamline gives (its own memory, kept while it is loaded).
unsafe fn names_of(names: *const *const c_char, count: u32) -> Vec<*const c_char> {
    if names.is_null() {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(names, count as usize) }.iter().copied().filter(|n| !n.is_null()).collect()
}

unsafe fn texts_of(names: *const *const c_char, count: u32) -> Vec<String> {
    unsafe { names_of(names, count) }.into_iter().map(|n| unsafe { CStr::from_ptr(n) }.to_string_lossy().into_owned()).collect()
}

/// Vulkan 1.2's feature `name` (as Streamline names them, after `sl_helpers_vk.h`).
fn feature12<'a>(f: &'a mut vk::PhysicalDeviceVulkan12Features, name: &str) -> Option<&'a mut vk::Bool32> {
    Some(match name {
        "samplerMirrorClampToEdge" => &mut f.sampler_mirror_clamp_to_edge,
        "drawIndirectCount" => &mut f.draw_indirect_count,
        "storageBuffer8BitAccess" => &mut f.storage_buffer8_bit_access,
        "uniformAndStorageBuffer8BitAccess" => &mut f.uniform_and_storage_buffer8_bit_access,
        "storagePushConstant8" => &mut f.storage_push_constant8,
        "shaderBufferInt64Atomics" => &mut f.shader_buffer_int64_atomics,
        "shaderSharedInt64Atomics" => &mut f.shader_shared_int64_atomics,
        "shaderFloat16" => &mut f.shader_float16,
        "shaderInt8" => &mut f.shader_int8,
        "descriptorIndexing" => &mut f.descriptor_indexing,
        "shaderInputAttachmentArrayDynamicIndexing" => &mut f.shader_input_attachment_array_dynamic_indexing,
        "shaderUniformTexelBufferArrayDynamicIndexing" => &mut f.shader_uniform_texel_buffer_array_dynamic_indexing,
        "shaderStorageTexelBufferArrayDynamicIndexing" => &mut f.shader_storage_texel_buffer_array_dynamic_indexing,
        "shaderUniformBufferArrayNonUniformIndexing" => &mut f.shader_uniform_buffer_array_non_uniform_indexing,
        "shaderSampledImageArrayNonUniformIndexing" => &mut f.shader_sampled_image_array_non_uniform_indexing,
        "shaderStorageBufferArrayNonUniformIndexing" => &mut f.shader_storage_buffer_array_non_uniform_indexing,
        "shaderStorageImageArrayNonUniformIndexing" => &mut f.shader_storage_image_array_non_uniform_indexing,
        "shaderInputAttachmentArrayNonUniformIndexing" => &mut f.shader_input_attachment_array_non_uniform_indexing,
        "shaderUniformTexelBufferArrayNonUniformIndexing" => &mut f.shader_uniform_texel_buffer_array_non_uniform_indexing,
        "shaderStorageTexelBufferArrayNonUniformIndexing" => &mut f.shader_storage_texel_buffer_array_non_uniform_indexing,
        "descriptorBindingUniformBufferUpdateAfterBind" => &mut f.descriptor_binding_uniform_buffer_update_after_bind,
        "descriptorBindingSampledImageUpdateAfterBind" => &mut f.descriptor_binding_sampled_image_update_after_bind,
        "descriptorBindingStorageImageUpdateAfterBind" => &mut f.descriptor_binding_storage_image_update_after_bind,
        "descriptorBindingStorageBufferUpdateAfterBind" => &mut f.descriptor_binding_storage_buffer_update_after_bind,
        "descriptorBindingUniformTexelBufferUpdateAfterBind" => &mut f.descriptor_binding_uniform_texel_buffer_update_after_bind,
        "descriptorBindingStorageTexelBufferUpdateAfterBind" => &mut f.descriptor_binding_storage_texel_buffer_update_after_bind,
        "descriptorBindingUpdateUnusedWhilePending" => &mut f.descriptor_binding_update_unused_while_pending,
        "descriptorBindingPartiallyBound" => &mut f.descriptor_binding_partially_bound,
        "descriptorBindingVariableDescriptorCount" => &mut f.descriptor_binding_variable_descriptor_count,
        "runtimeDescriptorArray" => &mut f.runtime_descriptor_array,
        "samplerFilterMinmax" => &mut f.sampler_filter_minmax,
        "scalarBlockLayout" => &mut f.scalar_block_layout,
        "imagelessFramebuffer" => &mut f.imageless_framebuffer,
        "uniformBufferStandardLayout" => &mut f.uniform_buffer_standard_layout,
        "shaderSubgroupExtendedTypes" => &mut f.shader_subgroup_extended_types,
        "separateDepthStencilLayouts" => &mut f.separate_depth_stencil_layouts,
        "hostQueryReset" => &mut f.host_query_reset,
        "timelineSemaphore" => &mut f.timeline_semaphore,
        "bufferDeviceAddress" => &mut f.buffer_device_address,
        "bufferDeviceAddressCaptureReplay" => &mut f.buffer_device_address_capture_replay,
        "bufferDeviceAddressMultiDevice" => &mut f.buffer_device_address_multi_device,
        "vulkanMemoryModel" => &mut f.vulkan_memory_model,
        "vulkanMemoryModelDeviceScope" => &mut f.vulkan_memory_model_device_scope,
        "vulkanMemoryModelAvailabilityVisibilityChains" => &mut f.vulkan_memory_model_availability_visibility_chains,
        "shaderOutputViewportIndex" => &mut f.shader_output_viewport_index,
        "shaderOutputLayer" => &mut f.shader_output_layer,
        "subgroupBroadcastDynamicId" => &mut f.subgroup_broadcast_dynamic_id,
        _ => return None,
    })
}

/// Vulkan 1.3's feature `name` (as Streamline names them).
fn feature13<'a>(f: &'a mut vk::PhysicalDeviceVulkan13Features, name: &str) -> Option<&'a mut vk::Bool32> {
    Some(match name {
        "robustImageAccess" => &mut f.robust_image_access,
        "inlineUniformBlock" => &mut f.inline_uniform_block,
        "descriptorBindingInlineUniformBlockUpdateAfterBind" => &mut f.descriptor_binding_inline_uniform_block_update_after_bind,
        "pipelineCreationCacheControl" => &mut f.pipeline_creation_cache_control,
        "privateData" => &mut f.private_data,
        "shaderDemoteToHelperInvocation" => &mut f.shader_demote_to_helper_invocation,
        "shaderTerminateInvocation" => &mut f.shader_terminate_invocation,
        "subgroupSizeControl" => &mut f.subgroup_size_control,
        "computeFullSubgroups" => &mut f.compute_full_subgroups,
        "synchronization2" => &mut f.synchronization2,
        "textureCompressionASTC_HDR" => &mut f.texture_compression_astc_hdr,
        "shaderZeroInitializeWorkgroupMemory" => &mut f.shader_zero_initialize_workgroup_memory,
        "dynamicRendering" => &mut f.dynamic_rendering,
        "shaderIntegerDotProduct" => &mut f.shader_integer_dot_product,
        "maintenance4" => &mut f.maintenance4,
        _ => return None,
    })
}

/// `path` as a zero-ended UTF-16 string.
fn wide(path: &Path) -> Box<[u16]> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy().encode_utf16().chain(Some(0)).collect()
    }
}

/// The public key of NVIDIA's own certificate, the one each Streamline program carries a second
/// signature from, as `CryptDecodeObjectEx` gives it (`CNG_RSA_PUBLIC_KEY_BLOB`): from
/// `s_rsaStreamlinePublicKey` in Streamline's `include/sl_security.h` (MIT licence).
#[cfg(windows)]
const STREAMLINE_PUBLIC_KEY: [u8; 411] = [
    0x52, 0x53, 0x41, 0x31, 0x00, 0x0c, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x80, 0x01, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0xc1, 0x8e, 0x40, 0xc3, 0xf5,
    0xa7, 0x01, 0x9a, 0x37, 0x6b, 0x47, 0xa8, 0x58, 0xe8, 0xbe, 0xe3, 0x55, 0x0a, 0xee, 0x0f, 0x0d,
    0x32, 0xaa, 0x12, 0xf9, 0x56, 0x7f, 0x5d, 0xfd, 0x82, 0x09, 0x33, 0x21, 0x42, 0xf2, 0xe8, 0x74,
    0x98, 0x51, 0xb3, 0x88, 0x74, 0xcd, 0x00, 0x6e, 0xb1, 0x08, 0x10, 0x4b, 0xf1, 0xda, 0xd6, 0x97,
    0x87, 0xd4, 0x9c, 0xb1, 0x13, 0xa8, 0xa2, 0x86, 0x15, 0x0e, 0xc1, 0xa5, 0x9c, 0xe5, 0x90, 0x9b,
    0xbe, 0x69, 0xdc, 0x6a, 0x82, 0xbe, 0xb4, 0x4b, 0x4b, 0xfa, 0x95, 0x8e, 0xc1, 0xfc, 0x2b, 0x61,
    0x95, 0xd1, 0x91, 0xed, 0xeb, 0x87, 0xe7, 0x09, 0x84, 0x05, 0x41, 0x03, 0xb0, 0x2d, 0xd4, 0x39,
    0x7f, 0x62, 0x06, 0x56, 0x33, 0x93, 0x7e, 0x77, 0x54, 0x06, 0x77, 0x2b, 0x75, 0x05, 0xbc, 0xeb,
    0x98, 0xea, 0xc0, 0xa2, 0xca, 0x98, 0x86, 0x0f, 0x10, 0x65, 0xde, 0x19, 0x2c, 0xa6, 0x1e, 0x93,
    0xb0, 0x92, 0x5d, 0x5f, 0x5b, 0x6f, 0x79, 0x6d, 0x2c, 0x76, 0xa6, 0x67, 0x50, 0xaa, 0x8f, 0xc2,
    0x4c, 0xf1, 0x08, 0xf7, 0xc0, 0x27, 0x29, 0xf0, 0x68, 0xf4, 0x64, 0x00, 0x1c, 0xb6, 0x28, 0x1e,
    0x25, 0xb8, 0xf3, 0x8a, 0xd1, 0x6e, 0x65, 0xa3, 0x61, 0x9d, 0xf8, 0xca, 0x4a, 0x41, 0x60, 0x80,
    0x62, 0xdf, 0x41, 0xa4, 0x8b, 0xdc, 0x97, 0xee, 0xeb, 0x64, 0x6f, 0xe4, 0x8f, 0x4b, 0xdf, 0x24,
    0x01, 0x80, 0xd9, 0xb4, 0x0a, 0xec, 0x0d, 0x3e, 0xb7, 0x76, 0xba, 0xe9, 0xe7, 0xde, 0x07, 0xdd,
    0x30, 0xc8, 0x4a, 0x14, 0x79, 0xec, 0x15, 0xed, 0x5c, 0xc6, 0xcc, 0xd4, 0xe6, 0x06, 0x3c, 0x42,
    0x92, 0x10, 0xf7, 0x7c, 0x80, 0x1e, 0x78, 0xd3, 0xb4, 0x9f, 0xc2, 0x3b, 0xa8, 0x7b, 0xa0, 0xe3,
    0x0c, 0xd9, 0xad, 0x2e, 0x09, 0x72, 0xe2, 0x8f, 0x54, 0x28, 0x87, 0x3c, 0xba, 0x7c, 0x97, 0x80,
    0xdc, 0x09, 0xb5, 0x12, 0x34, 0x78, 0x9a, 0x26, 0xd0, 0xa3, 0xa7, 0xa7, 0x1b, 0x25, 0x19, 0xe5,
    0x6e, 0xbe, 0xd7, 0x5a, 0x91, 0x32, 0xc4, 0xa9, 0x2f, 0xcc, 0xd5, 0x82, 0x4b, 0x5b, 0x9f, 0xad,
    0xf3, 0x2f, 0xed, 0x4f, 0x33, 0xe1, 0x50, 0x33, 0xd6, 0x90, 0x79, 0x22, 0xe5, 0x1c, 0xc7, 0x35,
    0xe7, 0x58, 0xe6, 0xb4, 0x8b, 0xc4, 0x28, 0x20, 0xec, 0xca, 0x70, 0xbb, 0x02, 0x1b, 0x48, 0xd8,
    0x84, 0x51, 0x24, 0x33, 0x2a, 0x08, 0xb1, 0x15, 0x4e, 0xbc, 0x88, 0xa5, 0xe1, 0x37, 0x76, 0x70,
    0xe6, 0xdf, 0x3f, 0x73, 0xfd, 0x0d, 0x8a, 0xd9, 0x0d, 0xa5, 0x35, 0xb2, 0xb4, 0x01, 0x42, 0x96,
    0xc4, 0xaa, 0x1c, 0xeb, 0x68, 0x62, 0x36, 0xbf, 0xef, 0x5e, 0x2a, 0x3d, 0x18, 0x91, 0x8b, 0x92,
    0x0a, 0x1e, 0xce, 0x98, 0x5b, 0x7b, 0x64, 0x42, 0x09, 0xb0, 0x1d,
];

/// Checks `path` as Streamline's guide asks before its program is loaded, and as its own
/// `sl::security::verifyEmbeddedSignature` does: a valid Windows signature (Authenticode) from a
/// publisher Windows trusts, checked offline (no revocation check, nothing fetched over the
/// network), and exactly one second signature, from NVIDIA's own certificate (its public key).
/// Besides, the Windows signature's own signer must be NVIDIA Corporation: the second signature
/// is not part of what the first signs, so it alone could be copied onto another program.
#[cfg(windows)]
fn verify_signature(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::Security::Cryptography::{CERT_STRONG_SIGN_OID_INFO_CHOICE, CERT_STRONG_SIGN_PARA, CERT_STRONG_SIGN_PARA_0};
    use windows_sys::Win32::Security::WinTrust::{
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WINTRUST_SIGNATURE_SETTINGS, WSS_GET_SECONDARY_SIG_COUNT,
        WSS_VERIFY_SPECIFIC, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
        WinVerifyTrust,
    };
    // The guide asks for the full path: never one Windows would look up.
    let path = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let path_text = wide(&path);
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path_text.as_ptr(),
        hFile: std::ptr::null_mut(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    // The first signature, verified with the strong-signing policy of the Windows in use, and
    // how many more there are.
    let mut policy = CERT_STRONG_SIGN_PARA {
        cbSize: size_of::<CERT_STRONG_SIGN_PARA>() as u32,
        dwInfoChoice: CERT_STRONG_SIGN_OID_INFO_CHOICE,
        Anonymous: CERT_STRONG_SIGN_PARA_0 { pszOID: c"1.3.6.1.4.1.311.72.1.1".as_ptr().cast_mut().cast() },
    };
    let mut settings = WINTRUST_SIGNATURE_SETTINGS {
        cbStruct: size_of::<WINTRUST_SIGNATURE_SETTINGS>() as u32,
        dwIndex: 0,
        dwFlags: WSS_GET_SECONDARY_SIG_COUNT | WSS_VERIFY_SPECIFIC,
        pCryptoPolicy: &mut policy,
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        pSignatureSettings: &mut settings,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe { WinVerifyTrust(std::ptr::null_mut(), &mut action, (&mut data as *mut WINTRUST_DATA).cast()) };
    let more = settings.cSecondarySigs;
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { WinVerifyTrust(std::ptr::null_mut(), &mut action, (&mut data as *mut WINTRUST_DATA).cast()) };
    let shown = path.display();
    if status != 0 {
        return Err(format!("{shown} has no valid signature (WinVerifyTrust {status:#x}): not loaded"));
    }
    if more != 1 {
        return Err(format!("{shown} has {more} signatures besides Windows' where NVIDIA's one should be: not loaded"));
    }
    match signed_by_nvidia(&path) {
        Ok(()) => Ok(()),
        Err(why) => Err(format!("{shown} is not NVIDIA's: {why}; not loaded")),
    }
}

/// What a signature's signer info holds, read from a message (`CryptMsgGetParam`), kept in a
/// buffer aligned for it.
#[cfg(windows)]
fn signer_info(message: *const std::ffi::c_void) -> Option<Vec<u64>> {
    use windows_sys::Win32::Security::Cryptography::{CMSG_SIGNER_INFO_PARAM, CryptMsgGetParam};
    let mut size = 0u32;
    if unsafe { CryptMsgGetParam(message, CMSG_SIGNER_INFO_PARAM, 0, std::ptr::null_mut(), &mut size) } == 0 || size == 0 {
        return None;
    }
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    let read = unsafe { CryptMsgGetParam(message, CMSG_SIGNER_INFO_PARAM, 0, buffer.as_mut_ptr().cast(), &mut size) };
    (read != 0).then_some(buffer)
}

/// The certificate in `store` that signed as `signer` did (its issuer and serial number), for
/// `use_certificate`; false if there is none, else what that gave.
#[cfg(windows)]
fn with_signer_certificate(
    store: windows_sys::Win32::Security::Cryptography::HCERTSTORE,
    signer: &windows_sys::Win32::Security::Cryptography::CMSG_SIGNER_INFO,
    use_certificate: impl FnOnce(&windows_sys::Win32::Security::Cryptography::CERT_CONTEXT) -> bool,
) -> bool {
    use windows_sys::Win32::Security::Cryptography::{
        CERT_FIND_SUBJECT_CERT, CERT_INFO, CertFindCertificateInStore, CertFreeCertificateContext, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
    };
    let wanted = CERT_INFO { Issuer: signer.Issuer, SerialNumber: signer.SerialNumber, ..Default::default() };
    let found = unsafe {
        CertFindCertificateInStore(store, X509_ASN_ENCODING | PKCS_7_ASN_ENCODING, 0, CERT_FIND_SUBJECT_CERT, (&wanted as *const CERT_INFO).cast(), std::ptr::null())
    };
    if found.is_null() {
        return false;
    }
    let good = use_certificate(unsafe { &*found });
    unsafe { CertFreeCertificateContext(found) };
    good
}

/// The organization a certificate is issued to (its subject's O).
#[cfg(windows)]
fn organization(certificate: &windows_sys::Win32::Security::Cryptography::CERT_CONTEXT) -> String {
    use windows_sys::Win32::Security::Cryptography::{CERT_NAME_ATTR_TYPE, CertGetNameStringW, szOID_ORGANIZATION_NAME};
    let mut name = [0u16; 256];
    let length = unsafe { CertGetNameStringW(certificate, CERT_NAME_ATTR_TYPE, 0, szOID_ORGANIZATION_NAME.cast(), name.as_mut_ptr(), name.len() as u32) };
    String::from_utf16_lossy(&name[..(length as usize).saturating_sub(1).min(name.len())])
}

/// Whether the second signature on `path` is from NVIDIA's own certificate, as
/// `sl::security::isSignedByNVIDIA` finds it: the signer of the signature nested in the first
/// (the attribute `1.3.6.1.4.1.311.2.4.1`), its public key NVIDIA's. And the first signature's
/// signer is NVIDIA Corporation.
#[cfg(windows)]
fn signed_by_nvidia(path: &Path) -> Result<(), String> {
    use std::ffi::{CStr, c_void};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CERT_CLOSE_STORE_FORCE_FLAG, CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED, CERT_QUERY_FORMAT_FLAG_BINARY, CERT_QUERY_OBJECT_FILE,
        CERT_STORE_PROV_PKCS7, CMSG_SIGNER_INFO, CNG_RSA_PUBLIC_KEY_BLOB, CRYPT_DECODE_ALLOC_FLAG, CRYPT_INTEGER_BLOB, CertCloseStore, CertOpenStore,
        CryptDecodeObjectEx, CryptMsgClose, CryptMsgOpenToDecode, CryptMsgUpdate, CryptQueryObject, HCERTSTORE, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
    };
    const ENCODING: u32 = X509_ASN_ENCODING | PKCS_7_ASN_ENCODING;
    const NESTED_SIGNATURE: &CStr = c"1.3.6.1.4.1.311.2.4.1";

    /// Closes what was opened, however this ends.
    struct Opened {
        stores: Vec<HCERTSTORE>,
        messages: Vec<*mut c_void>,
    }
    impl Drop for Opened {
        fn drop(&mut self) {
            for &message in &self.messages {
                unsafe { CryptMsgClose(message) };
            }
            for &store in &self.stores {
                unsafe { CertCloseStore(store, CERT_CLOSE_STORE_FORCE_FLAG) };
            }
        }
    }
    let mut opened = Opened { stores: Vec::new(), messages: Vec::new() };

    let path_text = wide(path);
    let (mut encoding, mut content, mut format) = (0, 0, 0);
    let (mut store, mut message): (HCERTSTORE, *mut c_void) = (std::ptr::null_mut(), std::ptr::null_mut());
    let queried = unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            path_text.as_ptr().cast(),
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_BINARY,
            0,
            &mut encoding,
            &mut content,
            &mut format,
            &mut store,
            &mut message,
            std::ptr::null_mut(),
        )
    };
    if !store.is_null() {
        opened.stores.push(store);
    }
    if !message.is_null() {
        opened.messages.push(message);
    }
    if queried == 0 {
        return Err("its signature could not be read".into());
    }
    let first = signer_info(message).ok_or("its signer could not be read")?;
    let first = unsafe { &*first.as_ptr().cast::<CMSG_SIGNER_INFO>() };

    // The first signature's signer, which Windows has verified the program against.
    let mut first_by = String::new();
    if !with_signer_certificate(store, first, |certificate| {
        first_by = organization(certificate);
        true
    }) {
        return Err("its signer's certificate is not in its signature".into());
    }
    if first_by != "NVIDIA Corporation" {
        return Err(format!("signed by \"{first_by}\""));
    }

    let attributes = if first.UnauthAttrs.rgAttr.is_null() {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(first.UnauthAttrs.rgAttr, first.UnauthAttrs.cAttr as usize) }
    };
    let nested = attributes
        .iter()
        .find(|a| !a.pszObjId.is_null() && unsafe { CStr::from_ptr(a.pszObjId.cast()) } == NESTED_SIGNATURE && a.cValue > 0 && !a.rgValue.is_null())
        .ok_or("no second signature")?;
    let blob: CRYPT_INTEGER_BLOB = unsafe { *nested.rgValue };

    let message = unsafe { CryptMsgOpenToDecode(ENCODING, 0, 0, 0, std::ptr::null(), std::ptr::null()) };
    if message.is_null() {
        return Err("its second signature could not be read".into());
    }
    opened.messages.push(message);
    if unsafe { CryptMsgUpdate(message, blob.pbData, blob.cbData, 1) } == 0 {
        return Err("its second signature could not be read".into());
    }
    let second = signer_info(message).ok_or("its second signer could not be read")?;
    let second = unsafe { &*second.as_ptr().cast::<CMSG_SIGNER_INFO>() };
    let store = unsafe { CertOpenStore(CERT_STORE_PROV_PKCS7, ENCODING, 0, 0, (&blob as *const CRYPT_INTEGER_BLOB).cast()) };
    if store.is_null() {
        return Err("the second signature's certificates could not be read".into());
    }
    opened.stores.push(store);
    let nvidias = with_signer_certificate(store, second, |certificate| {
        let info = unsafe { &*certificate.pCertInfo };
        let key = &info.SubjectPublicKeyInfo.PublicKey;
        let mut decoded: *mut u8 = std::ptr::null_mut();
        let mut length = 0u32;
        let read = unsafe {
            CryptDecodeObjectEx(
                ENCODING,
                CNG_RSA_PUBLIC_KEY_BLOB,
                key.pbData,
                key.cbData,
                CRYPT_DECODE_ALLOC_FLAG,
                std::ptr::null(),
                (&mut decoded as *mut *mut u8).cast(),
                &mut length,
            )
        };
        if read == 0 || decoded.is_null() {
            return false;
        }
        let same = unsafe { std::slice::from_raw_parts(decoded, length as usize) } == STREAMLINE_PUBLIC_KEY;
        unsafe { LocalFree(decoded.cast()) };
        same
    });
    if !nvidias {
        return Err("its second signature is not from NVIDIA's certificate".into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn verify_signature(path: &Path) -> Result<(), String> {
    Err(format!("{}: Streamline is loaded on Windows only", path.display()))
}

/// The context of one upscaler: Streamline's viewport, and the sizes it is readied for (drawn,
/// shown).
pub(crate) struct Context {
    viewport: u32,
    /// The sizes it was readied for (drawn, shown), and whether to denoise.
    ready: Option<(vk::Extent2D, vk::Extent2D, bool)>,
}

/// An image DLSS is given, with its view and how it was made.
#[derive(Clone, Copy)]
pub(crate) struct Image {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub format: vk::Format,
    pub extent: vk::Extent2D,
    pub usage: vk::ImageUsageFlags,
}

impl Image {
    /// As Streamline is told of it: in `layout` when DLSS reads or writes it.
    fn resource(&self, layout: vk::ImageLayout) -> Resource {
        Resource {
            base: Base::new(RESOURCE, 1),
            kind: TEX2D,
            native: self.image.as_raw() as *mut c_void,
            memory: std::ptr::null_mut(),
            view: self.view.as_raw() as *mut c_void,
            state: layout.as_raw() as u32,
            width: self.extent.width,
            height: self.extent.height,
            native_format: self.format.as_raw() as u32,
            mip_levels: 1,
            array_layers: 1,
            gpu_virtual_address: 0,
            flags: 0,
            usage: self.usage.as_raw(),
            internal_flags: 0,
            reserved: 0,
        }
    }
}

/// One picture's upscaling.
pub(crate) struct Frame {
    pub color: Image,
    pub depth: Image,
    pub motion: Image,
    pub reactive: Image,
    /// A 1x1 exposure (1), if given.
    pub exposure: Option<Image>,
    pub output: Image,
    pub jitter: [f32; 2],
    pub reset: bool,
    pub camera: crate::upscale::Camera,
    /// For Ray Reconstruction.
    pub guides: Option<Guides>,
}

/// What DLSS Ray Reconstruction denoises the picture by, in `GENERAL`: the colours of what each
/// pixel shows, diffuse and specular, and its normal and roughness (see pathtrace.wgsl's
/// `out_albedo` and the others), from `at` in them, at the size drawn.
pub(crate) struct Guides {
    pub albedo: Image,
    pub specular_albedo: Image,
    pub normal_roughness: Image,
    pub at: vk::Offset2D,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    /// Streamline is loaded only as NVIDIA signed it. The kits' programs are not in the
    /// repository: `SB4_KITS` names a folder with copies of them (`dlss/sl.interposer.dll`,
    /// `dlss/sl.dlss.dll`, `dlss/sl.dlss_d.dll`, `xess/libxess.dll`,
    /// `fsr/amd_fidelityfx_loader_vk.dll`).
    #[cfg(windows)]
    #[test]
    fn streamline_is_loaded_only_as_nvidia_signed_it() {
        let Some(kits) = std::env::var_os("SB4_KITS").map(std::path::PathBuf::from) else {
            eprintln!("SB4_KITS is not set: the kits' programs are not here to be checked");
            return;
        };
        for nvidias in ["dlss/sl.interposer.dll", "dlss/sl.dlss.dll", "dlss/sl.dlss_d.dll"] {
            assert_eq!(verify_signature(&kits.join(nvidias)), Ok(()), "{nvidias}");
        }
        // Signed by Intel and by AMD: Windows trusts both signatures (so it is the checks for
        // NVIDIA's that refuse them), and neither is NVIDIA's.
        for others in ["xess/libxess.dll", "fsr/amd_fidelityfx_loader_vk.dll"] {
            assert!(kits.join(others).is_file(), "{others} is not in SB4_KITS");
            let why = verify_signature(&kits.join(others)).unwrap_err();
            assert!(why.contains("besides Windows'") || why.contains("is not NVIDIA's"), "{why}");
        }
        // NVIDIA's program with one byte of its code changed: its signature no longer holds.
        let mut bytes = std::fs::read(kits.join("dlss/sl.interposer.dll")).unwrap();
        bytes[0x1800] ^= 0x40;
        let changed = std::env::temp_dir().join(format!("sb4-signed-{}.dll", std::process::id()));
        std::fs::write(&changed, &bytes).unwrap();
        let why = verify_signature(&changed).unwrap_err();
        let _ = std::fs::remove_file(&changed);
        assert!(why.contains("no valid signature"), "{why}");
    }

    /// The structures Streamline reads are laid out as its headers lay them out (x64).
    #[test]
    fn the_structures_are_laid_out_as_the_headers_say() {
        assert_eq!(size_of::<StructType>(), 16);
        assert_eq!(size_of::<Base>(), 32);
        assert_eq!(size_of::<Version>(), 12);
        assert_eq!(offset_of!(Preferences, show_console), 32);
        assert_eq!(offset_of!(Preferences, log_level), 36);
        assert_eq!(offset_of!(Preferences, paths_to_plugins), 40);
        assert_eq!(offset_of!(Preferences, path_to_logs_and_data), 56);
        assert_eq!(offset_of!(Preferences, flags), 88);
        assert_eq!(offset_of!(Preferences, features_to_load), 96);
        assert_eq!(offset_of!(Preferences, application_id), 108);
        assert_eq!(offset_of!(Preferences, engine_version), 120);
        assert_eq!(offset_of!(Preferences, render_api), 136);
        assert_eq!(size_of::<Preferences>(), 144);
        assert_eq!(offset_of!(FeatureRequirements, os_version_detected), 56);
        assert_eq!(offset_of!(FeatureRequirements, vk_num_compute_queues_required), 104);
        assert_eq!(offset_of!(FeatureRequirements, vk_device_extensions), 120);
        assert_eq!(offset_of!(FeatureRequirements, vk_instance_extensions), 136);
        assert_eq!(offset_of!(FeatureRequirements, vk_features13), 168);
        assert_eq!(size_of::<FeatureRequirements>(), 184);
        assert_eq!(size_of::<FeatureVersion>(), 56);
        assert_eq!(size_of::<AdapterInfo>(), 56);
        assert_eq!(offset_of!(VulkanInfo, compute_queue_index), 56);
        assert_eq!(offset_of!(VulkanInfo, use_native_optical_flow_mode), 80);
        assert_eq!(offset_of!(VulkanInfo, compute_queue_create_flags), 84);
        assert_eq!(size_of::<VulkanInfo>(), 96);
        assert_eq!(size_of::<ViewportHandle>(), 40);
        assert_eq!(offset_of!(Resource, native), 40);
        assert_eq!(offset_of!(Resource, state), 64);
        assert_eq!(offset_of!(Resource, gpu_virtual_address), 88);
        assert_eq!(offset_of!(Resource, usage), 100);
        assert_eq!(size_of::<Resource>(), 112);
        assert_eq!(offset_of!(ResourceTag, kind), 40);
        assert_eq!(offset_of!(ResourceTag, extent), 48);
        assert_eq!(size_of::<ResourceTag>(), 64);
        assert_eq!(offset_of!(Constants, jitter_offset), 352);
        assert_eq!(offset_of!(Constants, camera_pos), 376);
        assert_eq!(offset_of!(Constants, camera_near), 424);
        assert_eq!(offset_of!(Constants, depth_inverted), 444);
        assert_eq!(offset_of!(Constants, min_relative_linear_depth_object_separation), 452);
        assert_eq!(size_of::<Constants>(), 456);
        assert_eq!(offset_of!(DlssOptions, mode), 32);
        assert_eq!(offset_of!(DlssOptions, color_buffers_hdr), 56);
        assert_eq!(offset_of!(DlssOptions, dlaa_preset), 60);
        assert_eq!(offset_of!(DlssOptions, use_auto_exposure), 84);
        assert_eq!(size_of::<DlssOptions>(), 88);
        assert_eq!(offset_of!(DlssdOptions, color_buffers_hdr), 56);
        assert_eq!(offset_of!(DlssdOptions, normal_roughness_mode), 60);
        assert_eq!(offset_of!(DlssdOptions, world_to_camera_view), 64);
        assert_eq!(offset_of!(DlssdOptions, camera_view_to_world), 128);
        assert_eq!(offset_of!(DlssdOptions, alpha_upscaling_enabled), 192);
        assert_eq!(offset_of!(DlssdOptions, dlaa_preset), 196);
        assert_eq!(offset_of!(DlssdOptions, ultra_quality_preset), 216);
        assert_eq!(size_of::<DlssdOptions>(), 224);
        assert_eq!(size_of::<DlssOptimalSettingsOut>(), 64);
        assert_eq!(offset_of!(DlssgOptions, mode), 32);
        assert_eq!(offset_of!(DlssgOptions, ui_buffer_format), 88);
        assert_eq!(offset_of!(DlssgOptions, on_error_callback), 96);
        assert_eq!(offset_of!(DlssgOptions, reserved15), 104);
        assert_eq!(offset_of!(DlssgOptions, queue_parallelism_mode), 108);
        assert_eq!(offset_of!(DlssgOptions, enable_user_interface_recomposition), 112);
        assert_eq!(offset_of!(DlssgOptions, dynamic_target_frame_rate), 116);
        assert_eq!(size_of::<DlssgOptions>(), 120);
        assert_eq!(offset_of!(DlssgState, status), 40);
        assert_eq!(offset_of!(DlssgState, num_frames_actually_presented), 48);
        assert_eq!(offset_of!(DlssgState, is_vsync_support_available), 57);
        assert_eq!(offset_of!(DlssgState, inputs_processing_completion_fence), 64);
        assert_eq!(offset_of!(DlssgState, is_dynamic_mfg_supported), 80);
        assert_eq!(size_of::<DlssgState>(), 88);
        assert_eq!(offset_of!(ReflexOptions, use_markers_to_optimize), 40);
        assert_eq!(offset_of!(ReflexOptions, virtual_key), 42);
        assert_eq!(offset_of!(ReflexOptions, id_thread), 44);
        assert_eq!(size_of::<ReflexOptions>(), 48);
    }

    #[test]
    fn frame_generations_status_is_said_bit_by_bit() {
        assert_eq!(status_text(1, 480), "the window is too small for it (at least 480 pixels each way)");
        assert_eq!(status_text(2 | 8, 0), "it found no Reflex at work, the camera's values it was given are not valid");
        assert_eq!(status_text(1 << 5, 0), "status 0x20");
    }

    #[test]
    fn the_sdk_version_is_the_headers() {
        // `sl::kSDKVersion` for 2.14.16.
        assert_eq!(SDK_VERSION, 0x0002_000e_0010_fedc);
    }

    #[test]
    fn each_ratio_has_dlss_mode_whose_range_takes_it() {
        assert_eq!(mode_for(1.0, true), Some(DLAA));
        assert_eq!(mode_for(1.5, false), Some(MAX_QUALITY));
        assert_eq!(mode_for(1.7, false), Some(BALANCED));
        assert_eq!(mode_for(2.0, false), Some(MAX_PERFORMANCE));
        assert_eq!(mode_for(3.0, false), Some(ULTRA_PERFORMANCE));
        assert_eq!(mode_for(3.5, false), None);
    }

    #[test]
    fn a_mode_takes_its_range_of_sizes_or_its_one_size() {
        let e = |width, height| vk::Extent2D { width, height };
        let ranged = DlssOptimalSettings {
            optimal_render_width: 1280,
            optimal_render_height: 720,
            render_width_min: 960,
            render_height_min: 540,
            render_width_max: 1920,
            render_height_max: 1080,
            ..Default::default()
        };
        assert!(takes(&ranged, e(1280, 720)));
        assert!(takes(&ranged, e(1129, 635)));
        assert!(!takes(&ranged, e(640, 360)));
        let fixed = DlssOptimalSettings { optimal_render_width: 1280, optimal_render_height: 720, ..Default::default() };
        assert!(takes(&fixed, e(1280, 720)));
        assert!(!takes(&fixed, e(1281, 720)));
    }

    #[test]
    fn the_projection_and_its_inverse_undo_each_other() {
        let (p, q) = projection(0.8, 16.0 / 9.0, 10.0, 1000.0);
        for (i, row) in IDENTITY.iter().enumerate() {
            for (j, &want) in row.iter().enumerate() {
                let got: f32 = (0..4).map(|k| p[i][k] * q[k][j]).sum();
                assert!((got - want).abs() < 1e-4, "{i},{j}: {got}");
            }
        }
        // The near plane at depth 0, the far one at 1: (0, 0, z, 1) times the matrix.
        let depth = |z: f32| (z * p[2][2] + p[3][2]) / (z * p[2][3]);
        assert!(depth(-10.0).abs() < 1e-5);
        assert!((depth(-1000.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn its_result_codes_are_said_by_name() {
        assert_eq!(said(0), "ok");
        assert_eq!(said(7), "this graphics card is not supported");
        assert_eq!(said(39), "video memory ran out");
        assert_eq!(said(99), "Streamline code 99");
    }
}
