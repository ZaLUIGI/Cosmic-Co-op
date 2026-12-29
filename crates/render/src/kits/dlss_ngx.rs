//! NVIDIA DLSS super resolution and Ray Reconstruction on Linux, through NGX, the part of
//! NVIDIA's Linux driver that runs DLSS (`libnvidia-ngx.so.1`, installed with the driver).
//! Streamline, which the game uses on Windows ([`super::dlss`] there), has no Linux release; NGX
//! itself does, and its DLSS SDK (`github.com/NVIDIA/DLSS`) ships DLSS's Linux programs.
//!
//! Nothing of NVIDIA's is linked into the game, as on Windows: the driver's NGX core is loaded at
//! run time, and NGX loads DLSS's own programs (`libnvidia-ngx-dlss.so.<version>`,
//! `libnvidia-ngx-dlssd.so.<version>`) from the kit `sb4 build` fetched (pinned by hash; see
//! `crates/kits`), which it is told to look in. The functions are the NGX core's own exports,
//! declared as the SDK's headers (`nvsdk_ngx_vk.h`, `nvsdk_ngx_defs.h`, `nvsdk_ngx_params.h`,
//! `nvsdk_ngx_defs_dlssd.h`) lay them out. The SDK's static library, which applications usually
//! link, only finds the core and passes each call on to the export of the same arguments (its
//! `NVSDK_NGX_VULKAN_Init_with_ProjectID` calls the core's `..._Init_ProjectID_Ext`); what else
//! it does is done here: its `CreateFeature` gives every preset hint the application left unset
//! its default ([`PRESET_DEFAULTS`]). The SDK's helpers (`nvsdk_ngx_helpers_vk.h`,
//! `nvsdk_ngx_helpers_dlssd_vk.h`) are header code that sets named parameters: the ones the game
//! uses are set here as they set them. NGX's parameter maps are C++ objects: their `Set` and
//! `Get` are called through their virtual table, in the order the header declares them (the
//! static library's `NVSDK_NGX_Parameter_SetUI` and the others call the same slots).
//!
//! What DLSS is given is what Streamline is given on Windows (see [`super::dlss`]): the picture
//! (a perceptual one for super resolution, light for Ray Reconstruction), depth 0 near to 1 far,
//! motion vectors in pixels at the size drawn, not jittered, the jitter, the reactive mask as
//! DLSS's bias towards the current picture, an exposure of 1, and for Ray Reconstruction the
//! path tracer's guides with the roughness in the normals' w. DLSS's feature is made in the
//! first picture's command buffer after it is readied (NGX records its setup there).
//!
//! Not on Linux: DLSS frame generation, which NGX's Linux SDK has only as a feature the
//! application presents itself (Streamline's plugin does that on Windows), and Streamline's
//! Reflex (the game's own `VK_NV_low_latency2` is used, as without frame generation on Windows).

use super::Library;
use crate::gpu::{KitQueuePlaces, KitQueues};
use ash::vk;
use std::cell::{Cell, OnceCell};
use std::ffi::{CStr, c_char, c_void};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};

/// The kit's file the game looks for: DLSS super resolution's program, for NGX to load.
pub(crate) const PROGRAM: &str = sb4_hd::DLSS_LINUX_LIBRARY;

/// The driver's NGX core.
const CORE: &str = "libnvidia-ngx.so.1";

/// `NVSDK_NGX_Version_API` of the headers these declarations follow (DLSS SDK 310.9.16).
const SDK_VERSION: u32 = 0x15;

// `NVSDK_NGX_Result`.
const SUCCESS: u32 = 0x1;
fn failed(result: u32) -> bool {
    result & 0xFFF0_0000 == 0xBAD0_0000
}
fn said(result: u32) -> String {
    let what = match result {
        SUCCESS => "success",
        0xBAD0_0000 => "it failed",
        0xBAD0_0001 => "the feature is not supported",
        0xBAD0_0002 => "a platform error",
        0xBAD0_0003 => "the feature exists already",
        0xBAD0_0004 => "the feature was not found",
        0xBAD0_0005 => "a parameter is not valid",
        0xBAD0_0006 => "the scratch buffer is too small",
        0xBAD0_0007 => "NGX is not initialised",
        0xBAD0_0008 => "an input's format is not supported",
        0xBAD0_0009 => "a resource lacks its read-write flag",
        0xBAD0_000A => "an input is missing",
        0xBAD0_000B => "the feature could not be initialised",
        0xBAD0_000C => "it is out of date (the driver or DLSS's program)",
        0xBAD0_000D => "video memory ran out",
        0xBAD0_000E => "a format is not supported",
        0xBAD0_000F => "its data folder cannot be written",
        0xBAD0_0010 => "a parameter is not supported",
        0xBAD0_0011 => "it was denied",
        0xBAD0_0012 => "it is not implemented",
        _ => return format!("NGX result {result:#x}"),
    };
    what.to_string()
}

// `NVSDK_NGX_Feature`.
const FEATURE_SUPER_SAMPLING: u32 = 1;
const FEATURE_RAY_RECONSTRUCTION: u32 = 13;

fn feature_name(denoise: bool) -> &'static str {
    if denoise { "DLSS Ray Reconstruction" } else { "DLSS" }
}

// `NVSDK_NGX_PerfQuality_Value`.
const MAX_PERFORMANCE: i32 = 0;
const BALANCED: i32 = 1;
const MAX_QUALITY: i32 = 2;
const ULTRA_PERFORMANCE: i32 = 3;
const DLAA: i32 = 5;

// `NVSDK_NGX_DLSS_Feature_Flags`.
const FLAG_IS_HDR: i32 = 1 << 0;
const FLAG_MV_LOW_RES: i32 = 1 << 1;

// `NVSDK_NGX_DLSS_Denoise_Mode_DLUnified`, `NVSDK_NGX_DLSS_Roughness_Mode_Packed`,
// `NVSDK_NGX_DLSS_Depth_Type_HW`.
const DENOISE_DL_UNIFIED: i32 = 1;
const ROUGHNESS_PACKED: u32 = 1;
const DEPTH_HW: u32 = 1;

/// `NVSDK_NGX_ENGINE_TYPE_CUSTOM`.
const ENGINE_CUSTOM: u32 = 0;

/// Without an application id from NVIDIA, NGX asks for the engine and a project id: the engine is
/// "custom" (Starship's own renderer), and this the project's id (the one Streamline is given on Windows).
const PROJECT_ID: &CStr = c"0b6f1c52-8e3d-4a7b-9f21-5c8e4d2a7f63";
const ENGINE_VERSION: &CStr = c"sb4-render";

/// The preset hints the SDK's `NVSDK_NGX_VULKAN_CreateFeature` (in its static library) gives
/// their defaults where the application did not set them, with those defaults
/// (`NVSDK_NGX_DLSS_Hint_Render_Preset_*` with the "default" bit, as it sets them).
const PRESET_DEFAULTS: [(&CStr, u32); 13] = [
    (c"DLSS.Hint.Render.Preset.DLAA", 0x8000_000b),
    (c"DLSS.Hint.Render.Preset.Quality", 0x8000_000b),
    (c"DLSS.Hint.Render.Preset.Balanced", 0x8000_000b),
    (c"DLSS.Hint.Render.Preset.Performance", 0x8000_000d),
    (c"DLSS.Hint.Render.Preset.UltraQuality", 0x8000_000b),
    (c"DLSS.Hint.Render.Preset.UltraPerformance", 0x8000_000c),
    (c"RayReconstruction.Hint.Render.Preset.DLAA", 0x8000_0006),
    (c"RayReconstruction.Hint.Render.Preset.Quality", 0x8000_0006),
    (c"RayReconstruction.Hint.Render.Preset.Balanced", 0x8000_0006),
    (c"RayReconstruction.Hint.Render.Preset.Performance", 0x8000_0006),
    (c"RayReconstruction.Hint.Render.Preset.UltraQuality", 0x8000_0006),
    (c"RayReconstruction.Hint.Render.Preset.UltraPerformance", 0x8000_0006),
    (c"DLSSNR.Hint.Render.Preset", 0x8000_0002),
];

/// `NVSDK_NGX_Parameter`: a C++ object, whose first word is its virtual table. Its slots, in the
/// header's order: eight `Set`s (unsigned long long, float, double, unsigned int, int, two
/// Direct3D resources, void*), then the eight `Get`s of the same kinds, then `Reset`.
#[repr(C)]
struct Parameter {
    table: *const [*const c_void; 17],
}

/// A parameter map of NGX's.
#[derive(Clone, Copy)]
struct Params(*mut Parameter);

impl Params {
    fn slot<F: Copy>(self, i: usize) -> F {
        assert_eq!(size_of::<F>(), size_of::<usize>());
        unsafe { std::mem::transmute_copy::<*const c_void, F>(&(*(*self.0).table)[i]) }
    }
    fn set_ui(self, name: &CStr, value: u32) {
        let f: unsafe extern "C" fn(*mut Parameter, *const c_char, u32) = self.slot(3);
        unsafe { f(self.0, name.as_ptr(), value) }
    }
    fn set_i(self, name: &CStr, value: i32) {
        let f: unsafe extern "C" fn(*mut Parameter, *const c_char, i32) = self.slot(4);
        unsafe { f(self.0, name.as_ptr(), value) }
    }
    fn set_f(self, name: &CStr, value: f32) {
        let f: unsafe extern "C" fn(*mut Parameter, *const c_char, f32) = self.slot(1);
        unsafe { f(self.0, name.as_ptr(), value) }
    }
    fn set_ptr(self, name: &CStr, value: *const c_void) {
        let f: unsafe extern "C" fn(*mut Parameter, *const c_char, *const c_void) = self.slot(7);
        unsafe { f(self.0, name.as_ptr(), value) }
    }
    fn get_ui(self, name: &CStr) -> Option<u32> {
        let f: unsafe extern "C" fn(*mut Parameter, *const c_char, *mut u32) -> u32 = self.slot(11);
        let mut v = 0;
        (unsafe { f(self.0, name.as_ptr(), &mut v) } == SUCCESS).then_some(v)
    }
    fn get_i(self, name: &CStr) -> Option<i32> {
        let f: unsafe extern "C" fn(*mut Parameter, *const c_char, *mut i32) -> u32 = self.slot(12);
        let mut v = 0;
        (unsafe { f(self.0, name.as_ptr(), &mut v) } == SUCCESS).then_some(v)
    }
    fn get_ptr(self, name: &CStr) -> Option<*mut c_void> {
        let f: unsafe extern "C" fn(*mut Parameter, *const c_char, *mut *mut c_void) -> u32 = self.slot(15);
        let mut v = std::ptr::null_mut();
        (unsafe { f(self.0, name.as_ptr(), &mut v) } == SUCCESS && !v.is_null()).then_some(v)
    }
}

/// `NVSDK_NGX_PathListInfo`.
#[repr(C)]
struct PathListInfo {
    path: *const *const u32,
    length: u32,
}

/// `NVSDK_NGX_LoggingInfo`.
#[repr(C)]
struct LoggingInfo {
    callback: Option<unsafe extern "C" fn(*const c_char, u32, u32)>,
    minimum_level: u32,
    disable_other_sinks: bool,
}

/// `NVSDK_NGX_FeatureCommonInfo`.
#[repr(C)]
struct FeatureCommonInfo {
    path_list: PathListInfo,
    internal: *mut c_void,
    logging: LoggingInfo,
}

/// `NVSDK_NGX_ImageViewInfo_VK`.
#[repr(C)]
#[derive(Clone, Copy)]
struct ImageViewInfo {
    view: vk::ImageView,
    image: vk::Image,
    range: vk::ImageSubresourceRange,
    format: vk::Format,
    width: u32,
    height: u32,
}

/// `NVSDK_NGX_Resource_VK`, of an image view (`NVSDK_NGX_RESOURCE_VK_TYPE_VK_IMAGEVIEW`; the
/// union's other member, a buffer's, is smaller).
#[repr(C)]
#[derive(Clone, Copy)]
struct Resource {
    info: ImageViewInfo,
    kind: u32,
    read_write: bool,
}

/// The core's `NVSDK_NGX_VULKAN_Init_ProjectID_Ext`: the header's
/// `NVSDK_NGX_VULKAN_Init_with_ProjectID`, but with the SDK's version before the common info (as
/// the SDK's static library calls it; it is not in the headers).
type InitProjectId = unsafe extern "C" fn(
    project_id: *const c_char,
    engine: u32,
    engine_version: *const c_char,
    data_path: *const u32,
    instance: vk::Instance,
    physical: vk::PhysicalDevice,
    device: vk::Device,
    gipa: Option<vk::PFN_vkGetInstanceProcAddr>,
    gdpa: Option<vk::PFN_vkGetDeviceProcAddr>,
    version: u32,
    info: *const FeatureCommonInfo,
) -> u32;
type RequiredExtensions = unsafe extern "C" fn(*mut u32, *mut *const *const c_char, *mut u32, *mut *const *const c_char) -> u32;
type GetCapabilityParameters = unsafe extern "C" fn(*mut *mut Parameter) -> u32;
type DestroyParameters = unsafe extern "C" fn(*mut Parameter) -> u32;
type CreateFeature1 = unsafe extern "C" fn(vk::Device, vk::CommandBuffer, u32, *mut Parameter, *mut *mut c_void) -> u32;
type EvaluateFeature = unsafe extern "C" fn(vk::CommandBuffer, *const c_void, *mut Parameter, *const c_void) -> u32;
type ReleaseFeature = unsafe extern "C" fn(*mut c_void) -> u32;
/// The core's `NVSDK_NGX_VULKAN_Shutdown1`: the device, and where it says how many of NGX's
/// starts are left running (as the SDK's static library calls it; the header's takes the device
/// only).
type Shutdown1 = unsafe extern "C" fn(vk::Device, *mut u32) -> u32;
/// `PFN_NVSDK_NGX_DLSS_GetOptimalSettingsCallback`.
type OptimalSettings = unsafe extern "C" fn(*mut Parameter) -> u32;

/// What NGX says, through the game's log: its errors and warnings, or all of it with
/// `SB4_NGX_LOG` set.
unsafe extern "C" fn log(message: *const c_char, _level: u32, _source: u32) {
    if message.is_null() {
        return;
    }
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let text = text.trim_end();
    let all = std::env::var_os("SB4_NGX_LOG").is_some();
    let lower = text.to_ascii_lowercase();
    if all || lower.contains("error") || lower.contains("warning") || lower.contains("fail") {
        eprintln!("[ngx] {text}");
    }
}

/// A path as NGX takes it: `wchar_t`, which is 32 bits on Linux, ending in a zero.
fn wide(path: &Path) -> Box<[u32]> {
    path.to_string_lossy().chars().map(|c| c as u32).chain(Some(0)).collect()
}

/// The device's handles, once made, and what NGX gave for it.
struct Device {
    device: vk::Device,
    params: Params,
    ray_reconstruction: bool,
    /// `vkCmdPipelineBarrier2`, for Ray Reconstruction's guides.
    barrier: vk::PFN_vkCmdPipelineBarrier2,
}

/// The NGX core, loaded, with what DLSS needs asked for.
pub(crate) struct Dlss {
    init: InitProjectId,
    capability: GetCapabilityParameters,
    destroy_params: DestroyParameters,
    create: CreateFeature1,
    evaluate: EvaluateFeature,
    release: ReleaseFeature,
    shutdown: Shutdown1,
    instance_extensions: Vec<*const c_char>,
    device_extensions: Vec<*const c_char>,
    /// Where the kit's programs are, for NGX to look in, and where it may keep its data.
    _search: Box<[u32]>,
    _search_list: Box<[*const u32; 1]>,
    data: Box<[u32]>,
    info: Box<FeatureCommonInfo>,
    device: OnceCell<Device>,
    /// The Vulkan loader, whose functions NGX is given.
    vulkan: ash::Entry,
    /// Started and not yet shut down.
    running: Cell<bool>,
    /// The device NGX was started on, from its start (before [`Dlss::device`] is set, which is
    /// only once DLSS is found to run on it): what it is shut down for.
    started_on: Cell<vk::Device>,
    /// Never let go: NGX keeps its own threads and its programs loaded for the process.
    _library: ManuallyDrop<Library>,
}

impl Dlss {
    /// Loads the driver's NGX core, to run DLSS from the kit whose program is at `path`; frame
    /// generation (`generation`) has no Linux path here, which is said.
    pub(crate) fn load(path: &Path, generation: bool) -> Result<Dlss, String> {
        if generation {
            eprintln!("[render] DLSS frame generation: not on Linux (NGX's needs the game to present its pictures itself): shown without it");
        }
        let kit = path.parent().ok_or("DLSS's program has no folder")?;
        let library = Library::open(Path::new(CORE)).map_err(|e| format!("{e} (it comes with NVIDIA's driver)"))?;
        let required: RequiredExtensions = unsafe { library.function(c"NVSDK_NGX_VULKAN_RequiredExtensions")? };
        let (mut instance_count, mut instance_names, mut device_count, mut device_names) = (0, std::ptr::null(), 0, std::ptr::null());
        let result = unsafe { required(&mut instance_count, &mut instance_names, &mut device_count, &mut device_names) };
        if failed(result) {
            return Err(format!("NGX did not say what it needs of Vulkan: {}", said(result)));
        }
        let names = |list: *const *const c_char, count: u32| -> Vec<*const c_char> {
            if list.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(list, count as usize) }.to_vec() }
        };
        let search = wide(kit);
        let search_list = Box::new([search.as_ptr()]);
        let data_dir = data_folder();
        let _ = std::fs::create_dir_all(&data_dir);
        let data = wide(&data_dir);
        let info = Box::new(FeatureCommonInfo {
            path_list: PathListInfo { path: search_list.as_ptr(), length: 1 },
            internal: std::ptr::null_mut(),
            // `NVSDK_NGX_LOGGING_LEVEL_ON`, to the game's log only (no log files).
            logging: LoggingInfo { callback: Some(log), minimum_level: 1, disable_other_sinks: true },
        });
        let vulkan = unsafe { ash::Entry::load() }.map_err(|e| format!("the Vulkan loader is not available: {e}"))?;
        let dlss = unsafe {
            Dlss {
                init: library.function(c"NVSDK_NGX_VULKAN_Init_ProjectID_Ext")?,
                capability: library.function(c"NVSDK_NGX_VULKAN_GetCapabilityParameters")?,
                destroy_params: library.function(c"NVSDK_NGX_VULKAN_DestroyParameters")?,
                create: library.function(c"NVSDK_NGX_VULKAN_CreateFeature1")?,
                evaluate: library.function(c"NVSDK_NGX_VULKAN_EvaluateFeature")?,
                release: library.function(c"NVSDK_NGX_VULKAN_ReleaseFeature")?,
                shutdown: library.function(c"NVSDK_NGX_VULKAN_Shutdown1")?,
                instance_extensions: names(instance_names, instance_count),
                device_extensions: names(device_names, device_count),
                _search: search,
                _search_list: search_list,
                data,
                info,
                device: OnceCell::new(),
                vulkan,
                running: Cell::new(false),
                started_on: Cell::new(vk::Device::null()),
                _library: ManuallyDrop::new(library),
            }
        };
        Ok(dlss)
    }

    /// The instance extensions NGX needs, and the least Vulkan version.
    pub(crate) fn instance_needs(&self) -> Result<(Vec<*const c_char>, u32), String> {
        Ok((self.instance_extensions.clone(), vk::API_VERSION_1_3))
    }

    /// No queues of its own.
    pub(crate) fn queues_wanted(&self, _instance: &ash::Instance, _physical: vk::PhysicalDevice, _families: &[vk::QueueFamilyProperties]) -> KitQueues {
        KitQueues::default()
    }

    /// Reflex stays the game's own.
    pub(crate) fn does_latency(&self) -> bool {
        false
    }

    /// The device extensions NGX needs; `features` (the device's chain, with Vulkan 1.2's) has
    /// buffer device addresses turned on, which NGX uses, where the card has them.
    pub(crate) fn device_needs(&self, instance: &ash::Instance, physical: vk::PhysicalDevice, features: &mut *mut c_void) -> Result<Vec<*const c_char>, String> {
        let mut has12 = vk::PhysicalDeviceVulkan12Features::default();
        let mut query = vk::PhysicalDeviceFeatures2::default().push_next(&mut has12);
        unsafe { instance.get_physical_device_features2(physical, &mut query) };
        if has12.buffer_device_address != vk::TRUE {
            return Err("DLSS needs buffer device addresses, which this graphics card lacks".into());
        }
        let mut link = *features as *mut vk::BaseOutStructure;
        let mut on12 = std::ptr::null_mut::<vk::PhysicalDeviceVulkan12Features>();
        while !link.is_null() {
            if unsafe { (*link).s_type } == vk::StructureType::PHYSICAL_DEVICE_VULKAN_1_2_FEATURES {
                on12 = link.cast();
            }
            link = unsafe { (*link).p_next };
        }
        let on12 = unsafe { on12.as_mut() }.ok_or("the device's features have no Vulkan 1.2 structure to add to")?;
        on12.buffer_device_address = vk::TRUE;
        // Vulkan 1.2's own feature stands for the buffer device address extensions.
        Ok(self
            .device_extensions
            .iter()
            .copied()
            .filter(|&n| {
                let n = unsafe { CStr::from_ptr(n) };
                n != c"VK_KHR_buffer_device_address" && n != c"VK_EXT_buffer_device_address"
            })
            .collect())
    }

    /// Starts NGX on the device made with what it needs, and asks what of DLSS runs on it.
    pub(crate) fn device_made(&self, instance: vk::Instance, physical: vk::PhysicalDevice, device: vk::Device, _family: u32, _places: Option<&KitQueuePlaces>) -> Result<(), String> {
        let gipa = self.vulkan.static_fn().get_instance_proc_addr;
        let gdpa: vk::PFN_vkGetDeviceProcAddr = unsafe { gipa(instance, c"vkGetDeviceProcAddr".as_ptr()) }
            .map(|f| unsafe { std::mem::transmute::<unsafe extern "system" fn(), vk::PFN_vkGetDeviceProcAddr>(f) })
            .ok_or("Vulkan has no vkGetDeviceProcAddr")?;
        let barrier: vk::PFN_vkCmdPipelineBarrier2 = unsafe { gdpa(device, c"vkCmdPipelineBarrier2".as_ptr()) }
            .map(|f| unsafe { std::mem::transmute::<unsafe extern "system" fn(), vk::PFN_vkCmdPipelineBarrier2>(f) })
            .ok_or("the device has no vkCmdPipelineBarrier2")?;
        let result = unsafe {
            (self.init)(
                PROJECT_ID.as_ptr(),
                ENGINE_CUSTOM,
                ENGINE_VERSION.as_ptr(),
                self.data.as_ptr(),
                instance,
                physical,
                device,
                Some(gipa),
                Some(gdpa),
                SDK_VERSION,
                &*self.info,
            )
        };
        if failed(result) {
            return Err(format!("NGX could not be started: {}", said(result)));
        }
        self.running.set(true);
        self.started_on.set(device);
        let mut raw = std::ptr::null_mut();
        let result = unsafe { (self.capability)(&mut raw) };
        if failed(result) || raw.is_null() {
            if !raw.is_null() {
                unsafe { (self.destroy_params)(raw) };
            }
            self.shut_down();
            return Err(format!("NGX did not say what it can do: {}", said(result)));
        }
        let params = Params(raw);
        let available = |prefix: &str| params.get_i(&cstring(&format!("{prefix}.Available"))).unwrap_or(0) != 0;
        if !available("SuperSampling") {
            let needs_driver = params.get_i(c"SuperSampling.NeedsUpdatedDriver").unwrap_or(0) != 0;
            let init = params.get_i(c"SuperSampling.FeatureInitResult").map(|r| said(r as u32)).unwrap_or_else(|| "no reason given".into());
            // (Read before the map is let go of.)
            let driver = (params_or(params, c"SuperSampling.MinDriverVersionMajor"), params_or(params, c"SuperSampling.MinDriverVersionMinor"));
            unsafe { (self.destroy_params)(raw) };
            self.shut_down();
            return Err(match needs_driver {
                true => format!("DLSS needs a newer NVIDIA driver (at least {}.{})", driver.0, driver.1),
                false => format!("DLSS cannot run here: {init}"),
            });
        }
        let ray_reconstruction = available("SuperSamplingDenoising");
        match ray_reconstruction {
            true => eprintln!("[render] DLSS Ray Reconstruction is offered (NGX)"),
            false => {
                let init = params.get_i(c"SuperSamplingDenoising.FeatureInitResult").map(|r| said(r as u32)).unwrap_or_else(|| "not found".into());
                eprintln!("[render] DLSS Ray Reconstruction is not offered: {init}");
            }
        }
        eprintln!("[render] DLSS is ready (NGX, NVIDIA's driver; DLSS's programs from {})", path_of(&self._search).display());
        let _ = self.device.set(Device { device, params, ray_reconstruction, barrier });
        Ok(())
    }

    /// No frame generation on Linux.
    pub(crate) fn generating(&self) -> bool {
        false
    }

    pub(crate) fn surface_proc_addr(&self) -> Option<vk::PFN_vkGetInstanceProcAddr> {
        None
    }

    /// The swapchain's functions are the game's own.
    pub(crate) fn device_proc_addr(&self) -> Option<vk::PFN_vkGetDeviceProcAddr> {
        None
    }

    pub(crate) fn unload_generation(&self) {}
    pub(crate) fn begin_frame(&self) {}
    pub(crate) fn mark(&self, _marker: Marker) {}
    pub(crate) fn set_reflex(&self, _boost: bool) {}

    pub(crate) fn set_generation(&self, _on: bool) -> Result<(), String> {
        Ok(())
    }

    pub(crate) fn generation_state(&self) -> Result<Generated, String> {
        Ok(Generated { pictures: 1, passing: None })
    }

    pub(crate) fn tag_shown(&self, _cmd: vk::CommandBuffer, _rect: (i32, i32, i32, i32)) -> Result<(), String> {
        Ok(())
    }

    /// Whether DLSS Ray Reconstruction can denoise the path tracer's light (see [`Dlss::fit`]).
    pub(crate) fn has_ray_reconstruction(&self) -> bool {
        self.device.get().is_some_and(|d| d.ray_reconstruction)
    }

    /// An upscaler of its own.
    pub(crate) fn context(&self) -> Context {
        Context { ready: None, handle: Cell::new(std::ptr::null_mut()) }
    }

    /// Readies `context` for pictures drawn at `input` and shown at `output`: the mode whose
    /// range of sizes takes it, of DLSS's upscaler, or with `denoise` of Ray Reconstruction. The
    /// feature itself is made with the first picture ([`Dlss::evaluate`]). Nothing is done when
    /// it is ready for these already; else it was let go of ([`Dlss::free`]).
    pub(crate) fn fit(&self, context: &mut Context, input: vk::Extent2D, output: vk::Extent2D, denoise: bool) -> Result<(), String> {
        if context.ready.is_some_and(|r| r.input == input && r.output == output && r.denoise == denoise) {
            return Ok(());
        }
        context.ready = None;
        let what = feature_name(denoise);
        let d = self.device.get().ok_or("DLSS was not given the device")?;
        if denoise && !d.ray_reconstruction {
            return Err("DLSS Ray Reconstruction did not load".into());
        }
        let ratio = (output.width as f32 / input.width.max(1) as f32).max(output.height as f32 / input.height.max(1) as f32);
        let mode = mode_for(ratio, input == output).ok_or_else(|| format!("{what} takes pictures at most 3x smaller than shown, not {ratio:.2}x"))?;
        let p = d.params;
        let callback = if denoise { c"DLSSDOptimalSettingsCallback" } else { c"DLSSOptimalSettingsCallback" };
        let Some(callback) = p.get_ptr(callback) else {
            return Err(format!("{what} is out of date: it has no optimal settings"));
        };
        p.set_ui(c"Width", output.width);
        p.set_ui(c"Height", output.height);
        p.set_i(c"PerfQualityValue", mode);
        p.set_i(c"RTXValue", 0);
        let result = unsafe { std::mem::transmute::<*mut c_void, OptimalSettings>(callback)(p.0) };
        if failed(result) {
            return Err(format!("{what} has no {} mode for {}x{}: {}", mode_name(mode), output.width, output.height, said(result)));
        }
        let optimal = (p.get_ui(c"OutWidth").unwrap_or(0), p.get_ui(c"OutHeight").unwrap_or(0));
        let max = (p.get_ui(c"DLSS.Get.Dynamic.Max.Render.Width").unwrap_or(optimal.0), p.get_ui(c"DLSS.Get.Dynamic.Max.Render.Height").unwrap_or(optimal.1));
        let min = (p.get_ui(c"DLSS.Get.Dynamic.Min.Render.Width").unwrap_or(optimal.0), p.get_ui(c"DLSS.Get.Dynamic.Min.Render.Height").unwrap_or(optimal.1));
        let takes = match max {
            (0, _) | (_, 0) => (input.width, input.height) == optimal,
            _ => (min.0..=max.0).contains(&input.width) && (min.1..=max.1).contains(&input.height),
        };
        if !takes {
            return Err(format!(
                "{what}'s {} mode takes {}x{} to {}x{} for {}x{}, not {}x{}",
                mode_name(mode),
                min.0,
                min.1,
                max.0,
                max.1,
                output.width,
                output.height,
                input.width,
                input.height
            ));
        }
        eprintln!("[render] {what} (NGX): {} mode, {}x{} drawn, {}x{} shown", mode_name(mode), input.width, input.height, output.width, output.height);
        context.ready = Some(Ready { input, output, denoise, mode });
        Ok(())
    }

    /// Makes the feature `context` was readied for, recorded into `cmd` (NGX records its setup
    /// there), as the SDK's helpers make it.
    fn make(&self, d: &Device, ready: Ready, cmd: vk::CommandBuffer) -> Result<*mut c_void, String> {
        let p = d.params;
        p.set_ui(c"CreationNodeMask", 1);
        p.set_ui(c"VisibilityNodeMask", 1);
        p.set_ui(c"Width", ready.input.width);
        p.set_ui(c"Height", ready.input.height);
        p.set_ui(c"OutWidth", ready.output.width);
        p.set_ui(c"OutHeight", ready.output.height);
        p.set_i(c"PerfQualityValue", ready.mode);
        // Motion vectors at the size drawn, not jittered; depth not inverted; for Ray
        // Reconstruction the picture is light (HDR), for super resolution a perceptual one.
        let flags = FLAG_MV_LOW_RES | if ready.denoise { FLAG_IS_HDR } else { 0 };
        p.set_i(c"DLSS.Feature.Create.Flags", flags);
        p.set_i(c"DLSS.Enable.Output.Subrects", 0);
        if ready.denoise {
            p.set_i(c"DLSS.Denoise.Mode", DENOISE_DL_UNIFIED);
            p.set_ui(c"DLSS.Roughness.Mode", ROUGHNESS_PACKED);
            p.set_ui(c"DLSS.Use.HW.Depth", DEPTH_HW);
        } else {
            // (As it is where Ray Reconstruction has never been made: the map keeps its mode.)
            p.set_i(c"DLSS.Denoise.Mode", 0);
        }
        for (name, default) in PRESET_DEFAULTS {
            if p.get_ui(name).is_none_or(|v| v == 0) {
                p.set_ui(name, default);
            }
        }
        let feature = if ready.denoise { FEATURE_RAY_RECONSTRUCTION } else { FEATURE_SUPER_SAMPLING };
        let mut handle = std::ptr::null_mut();
        let result = unsafe { (self.create)(d.device, cmd, feature, p.0, &mut handle) };
        if failed(result) || handle.is_null() {
            return Err(format!("{} could not be made: {}", feature_name(ready.denoise), said(result)));
        }
        Ok(handle)
    }

    /// Records the upscaling of one picture into `cmd`: the inputs in `SHADER_READ_ONLY_OPTIMAL`,
    /// the output in `GENERAL`, and left so (NGX puts back what it changes). The guides, in
    /// `GENERAL`, are read in `SHADER_READ_ONLY_OPTIMAL` and put back.
    pub(crate) fn evaluate(&self, context: &Context, cmd: vk::CommandBuffer, frame: &Frame) -> Result<(), String> {
        let Some(ready) = context.ready else { return Err("DLSS is not readied".into()) };
        let d = self.device.get().ok_or("DLSS was not given the device")?;
        let guides = match (ready.denoise, &frame.guides) {
            (true, None) => return Err("DLSS Ray Reconstruction was given no guides".into()),
            (true, guides) => guides.as_ref(),
            (false, _) => None,
        };
        if context.handle.get().is_null() {
            context.handle.set(self.make(d, ready, cmd)?);
        }
        let p = d.params;
        let input = ready.input;
        // (Each image's own size; the part of it drawn is given as the render subrect.)
        let resource = |i: &Image, write: bool| Resource {
            info: ImageViewInfo {
                view: i.view,
                image: i.image,
                range: vk::ImageSubresourceRange { aspect_mask: aspect_of(i.format), base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 },
                format: i.format,
                width: i.extent.width,
                height: i.extent.height,
            },
            kind: 0,
            read_write: write,
        };
        let color = resource(&frame.color, false);
        let out = resource(&frame.output, true);
        let depth = resource(&frame.depth, false);
        let motion = resource(&frame.motion, false);
        let reactive = resource(&frame.reactive, false);
        let exposure = frame.exposure.as_ref().map(|e| resource(e, false));
        let ptr = |r: &Resource| r as *const Resource as *const c_void;
        p.set_ptr(c"Color", ptr(&color));
        p.set_ptr(c"Output", ptr(&out));
        p.set_ptr(c"Depth", ptr(&depth));
        p.set_ptr(c"MotionVectors", ptr(&motion));
        p.set_ptr(c"DLSS.Input.Bias.Current.Color.Mask", ptr(&reactive));
        p.set_ptr(c"ExposureTexture", exposure.as_ref().map_or(std::ptr::null(), ptr));
        p.set_f(c"Jitter.Offset.X", frame.jitter[0]);
        p.set_f(c"Jitter.Offset.Y", frame.jitter[1]);
        p.set_f(c"Sharpness", 0.0);
        p.set_i(c"Reset", frame.reset as i32);
        // The motion vectors are in pixels already.
        p.set_f(c"MV.Scale.X", 1.0);
        p.set_f(c"MV.Scale.Y", 1.0);
        p.set_ui(c"DLSS.Render.Subrect.Dimensions.Width", input.width);
        p.set_ui(c"DLSS.Render.Subrect.Dimensions.Height", input.height);
        p.set_f(c"DLSS.Pre.Exposure", 1.0);
        p.set_f(c"DLSS.Exposure.Scale", 1.0);
        // Ray Reconstruction's guides, and the camera's matrices (row vectors times the matrix:
        // the path tracer's world is the camera's space, so world to view is the identity).
        let matrices = camera_matrices(frame, input);
        let guide_resources = guides.map(|g| [resource(&g.albedo, false), resource(&g.specular_albedo, false), resource(&g.normal_roughness, false)]);
        if let (Some(g), Some([albedo, specular, normal])) = (guides, &guide_resources) {
            p.set_ptr(c"DLSS.Input.DiffuseAlbedo", ptr(albedo));
            p.set_ptr(c"DLSS.Input.SpecularAlbedo", ptr(specular));
            p.set_ptr(c"GBuffer.Normals", ptr(normal));
            p.set_ptr(c"GBuffer.Roughness", std::ptr::null());
            let (x, y) = (g.at.x.max(0) as u32, g.at.y.max(0) as u32);
            for name in ["DiffuseAlbedo", "SpecularAlbedo", "Normals"] {
                p.set_ui(&cstring(&format!("DLSS.Input.{name}.Subrect.Base.X")), x);
                p.set_ui(&cstring(&format!("DLSS.Input.{name}.Subrect.Base.Y")), y);
            }
            p.set_ptr(c"WorldToViewMatrix", matrices.world_to_view.as_ptr().cast());
            p.set_ptr(c"ViewToClipMatrix", matrices.view_to_clip.as_ptr().cast());
            guide_layouts(d, cmd, g, vk::ImageLayout::GENERAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        }
        let result = unsafe { (self.evaluate)(cmd, context.handle.get(), p.0, std::ptr::null()) };
        if let Some(g) = guides {
            guide_layouts(d, cmd, g, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::ImageLayout::GENERAL);
        }
        // (The pointers given are to this frame's resources: none is kept past it.)
        for name in [c"Color", c"Output", c"Depth", c"MotionVectors", c"DLSS.Input.Bias.Current.Color.Mask", c"ExposureTexture"] {
            p.set_ptr(name, std::ptr::null());
        }
        // (Nor Ray Reconstruction's: super resolution is made and run from the same map once that
        // is off.)
        if guides.is_some() {
            for name in [c"DLSS.Input.DiffuseAlbedo", c"DLSS.Input.SpecularAlbedo", c"GBuffer.Normals", c"WorldToViewMatrix", c"ViewToClipMatrix"] {
                p.set_ptr(name, std::ptr::null());
            }
        }
        if failed(result) {
            return Err(format!("{} could not upscale: {}", feature_name(ready.denoise), said(result)));
        }
        Ok(())
    }

    /// Lets go of what DLSS made for `context` (it is readied again with [`Dlss::fit`]), with
    /// the GPU done with it.
    pub(crate) fn free(&self, context: &mut Context) {
        context.ready = None;
        let handle = context.handle.replace(std::ptr::null_mut());
        if !handle.is_null() && self.running.get() {
            let result = unsafe { (self.release)(handle) };
            if failed(result) {
                eprintln!("[render] DLSS's feature was not let go of: {}", said(result));
            }
        }
    }

    /// Shuts NGX down for the device: before the device is gone (said once).
    pub(crate) fn shut_down(&self) {
        if self.running.replace(false) {
            if let Some(d) = self.device.get() {
                unsafe { (self.destroy_params)(d.params.0) };
            }
            // Also where DLSS was found not to run on the device, after NGX had started on it
            // (whose parameters were let go of there).
            let mut left = 0;
            let result = unsafe { (self.shutdown)(self.started_on.get(), &mut left) };
            if failed(result) {
                eprintln!("[render] NGX did not shut down cleanly: {}", said(result));
            }
        }
    }
}

impl Drop for Dlss {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// A number from NGX's parameters, or "?".
fn params_or(p: Params, name: &CStr) -> String {
    p.get_ui(name).map_or_else(|| "?".into(), |v| v.to_string())
}

fn cstring(text: &str) -> std::ffi::CString {
    std::ffi::CString::new(text).expect("no zero in a parameter's name")
}

/// The path NGX was given, back from its `wchar_t`s.
fn path_of(wide: &[u32]) -> PathBuf {
    PathBuf::from(wide.iter().take_while(|&&c| c != 0).filter_map(|&c| char::from_u32(c)).collect::<String>())
}

/// Where NGX may keep its data (it writes nothing there while its log goes to the game's):
/// `ngx` beside the settings.
fn data_folder() -> PathBuf {
    sb4_settings::Settings::default_dir().join("ngx")
}

/// The aspect an image of `format` is read by.
fn aspect_of(format: vk::Format) -> vk::ImageAspectFlags {
    match format {
        vk::Format::D16_UNORM | vk::Format::D32_SFLOAT | vk::Format::X8_D24_UNORM_PACK32 => vk::ImageAspectFlags::DEPTH,
        vk::Format::D16_UNORM_S8_UINT | vk::Format::D24_UNORM_S8_UINT | vk::Format::D32_SFLOAT_S8_UINT => vk::ImageAspectFlags::DEPTH,
        _ => vk::ImageAspectFlags::COLOR,
    }
}

/// Moves Ray Reconstruction's guides from `from` to `to`, everything before done with them.
fn guide_layouts(d: &Device, cmd: vk::CommandBuffer, g: &Guides, from: vk::ImageLayout, to: vk::ImageLayout) {
    let barriers: Vec<vk::ImageMemoryBarrier2> = [&g.albedo, &g.specular_albedo, &g.normal_roughness]
        .iter()
        .map(|i| {
            vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                .src_access_mask(vk::AccessFlags2::MEMORY_WRITE | vk::AccessFlags2::MEMORY_READ)
                .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                .dst_access_mask(vk::AccessFlags2::MEMORY_WRITE | vk::AccessFlags2::MEMORY_READ)
                .old_layout(from)
                .new_layout(to)
                .image(i.image)
                .subresource_range(vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1))
        })
        .collect();
    unsafe { (d.barrier)(cmd, &vk::DependencyInfo::default().image_memory_barriers(&barriers)) };
}

/// Ray Reconstruction's camera matrices, row-major, row vectors times the matrix.
struct Matrices {
    world_to_view: [[f32; 4]; 4],
    view_to_clip: [[f32; 4]; 4],
}

fn camera_matrices(frame: &Frame, input: vk::Extent2D) -> Matrices {
    let camera = frame.camera;
    let aspect = input.width.max(1) as f32 / input.height.max(1) as f32;
    let y = 1.0 / (camera.fov_y * 0.5).tan();
    let x = y / aspect;
    let a = camera.far / (camera.near - camera.far);
    let b = camera.near * camera.far / (camera.near - camera.far);
    Matrices {
        world_to_view: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
        view_to_clip: [[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, a, -1.0], [0.0, 0.0, b, 0.0]],
    }
}

/// The DLSS mode whose range of sizes takes a picture drawn `ratio` times smaller than it is
/// shown (DLSS's own ratios: 1.5, 1.72, 2 and 3), or none past the largest.
fn mode_for(ratio: f32, same_size: bool) -> Option<i32> {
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

fn mode_name(mode: i32) -> &'static str {
    match mode {
        DLAA => "DLAA",
        MAX_QUALITY => "Quality",
        BALANCED => "Balanced",
        MAX_PERFORMANCE => "Performance",
        ULTRA_PERFORMANCE => "Ultra performance",
        _ => "other",
    }
}

/// What a context was readied for.
#[derive(Clone, Copy)]
struct Ready {
    input: vk::Extent2D,
    output: vk::Extent2D,
    denoise: bool,
    mode: i32,
}

/// The context of one upscaler: the sizes it is readied for, and NGX's feature, once made.
pub(crate) struct Context {
    ready: Option<Ready>,
    handle: Cell<*mut c_void>,
}

/// The Reflex and PC latency markers Streamline takes on Windows; nothing is done with them here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
#[allow(dead_code)]
pub(crate) enum Marker {
    SimulationStart = 0,
    SimulationEnd = 1,
    RenderSubmitStart = 2,
    RenderSubmitEnd = 3,
    PresentStart = 4,
    PresentEnd = 5,
}

/// What frame generation did with a frame: there is none here, so one picture each.
pub(crate) struct Generated {
    pub pictures: u32,
    pub passing: Option<String>,
}

/// An image DLSS is given, with its view and how it was made.
#[derive(Clone, Copy)]
pub(crate) struct Image {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub format: vk::Format,
    pub extent: vk::Extent2D,
    #[allow(dead_code)]
    pub usage: vk::ImageUsageFlags,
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
/// pixel shows, diffuse and specular, and its normal and roughness, from `at` in them, at the
/// size drawn.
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

    /// The structures are laid out as the SDK's headers lay them out (x86-64 Linux, checked
    /// against the headers compiled with GCC).
    #[test]
    fn the_structures_are_laid_out_as_the_headers_say() {
        assert_eq!(size_of::<ImageViewInfo>(), 48);
        assert_eq!(offset_of!(ImageViewInfo, format), 36);
        assert_eq!(offset_of!(ImageViewInfo, width), 40);
        assert_eq!(size_of::<Resource>(), 56);
        assert_eq!(offset_of!(Resource, kind), 48);
        assert_eq!(offset_of!(Resource, read_write), 52);
        assert_eq!(size_of::<FeatureCommonInfo>(), 40);
        assert_eq!(offset_of!(FeatureCommonInfo, internal), 16);
        assert_eq!(offset_of!(FeatureCommonInfo, logging), 24);
        assert_eq!(size_of::<LoggingInfo>(), 16);
    }

    #[test]
    fn results_are_said_by_name() {
        assert!(!failed(SUCCESS));
        assert!(failed(0xBAD0_000C));
        assert!(said(0xBAD0_000C).contains("out of date"));
        assert!(said(0x1234).contains("0x1234"));
    }

    #[test]
    fn each_ratio_has_its_dlss_mode() {
        assert_eq!(mode_for(1.0, true), Some(DLAA));
        assert_eq!(mode_for(1.5, false), Some(MAX_QUALITY));
        assert_eq!(mode_for(1.7, false), Some(BALANCED));
        assert_eq!(mode_for(2.0, false), Some(MAX_PERFORMANCE));
        assert_eq!(mode_for(3.0, false), Some(ULTRA_PERFORMANCE));
        assert_eq!(mode_for(3.5, false), None);
    }

    #[test]
    fn a_path_goes_to_ngx_as_wide_characters_and_back() {
        let path = Path::new("/opt/starship/hd/kits/dlss");
        let w = wide(path);
        assert_eq!(*w.last().unwrap(), 0);
        assert_eq!(path_of(&w), path);
    }
}
