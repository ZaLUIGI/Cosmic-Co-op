//! Makes a Vulkan swapchain with an HDR colour space on a layer that belongs to no window, and says
//! what MoltenVK made of the layer: its pixel format, its colour space and whether it asks for
//! extended dynamic range (EDR) content. Then it asks the screens what they say of EDR (what the
//! game's HDR settings read). Nothing is opened or shown: `cargo run -p sb4-render --example
//! hdr_probe`. MoltenVK sets the layer itself for the HDR colour space; the renderer's own use of
//! it is checked by `cargo test -p sb4-render --lib a_mac_ -- --ignored --nocapture`.

#[cfg(target_os = "macos")]
fn main() {
    use ash::vk;
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use objc2_quartz_core::CAMetalLayer;
    use std::ffi::{CStr, c_void};

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_msgSend();
        fn sel_registerName(name: *const std::ffi::c_char) -> *const c_void;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCopyName(space: *const c_void) -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringGetCString(text: *const c_void, buffer: *mut std::ffi::c_char, size: isize, encoding: u32) -> u8;
        fn CFRelease(object: *const c_void);
    }

    /// The layer's pixel format, colour space name and EDR request, as one line.
    fn describe(layer: &CAMetalLayer) -> String {
        // SAFETY: plain property reads of a layer that is alive, the colour space's name copied
        // (and let go) as CoreFoundation says.
        unsafe {
            let format = layer.pixelFormat();
            let edr = layer.wantsExtendedDynamicRangeContent();
            // (`colorspace` is not in the bindings: asked by hand, a pointer or null.)
            let send: unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void = std::mem::transmute(objc_msgSend as *const ());
            let space = send((layer as *const CAMetalLayer).cast(), sel_registerName(c"colorspace".as_ptr()));
            let name = if space.is_null() {
                "none".to_string()
            } else {
                let text = CGColorSpaceCopyName(space);
                if text.is_null() {
                    "unnamed".to_string()
                } else {
                    let mut buffer = [0 as std::ffi::c_char; 128];
                    let ok = CFStringGetCString(text, buffer.as_mut_ptr(), 128, 0x0800_0100) != 0;
                    CFRelease(text);
                    if ok { CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned() } else { "unreadable".into() }
                }
            };
            format!("pixelFormat {} (MTLPixelFormat), colorspace {name}, wantsExtendedDynamicRangeContent {edr}", format.0)
        }
    }

    fn fail(what: &str, e: impl std::fmt::Display) -> ! {
        eprintln!("hdr_probe: {what}: {e}");
        std::process::exit(1);
    }

    // What the screens say of EDR, asked on the main thread as the game's window does.
    let main = MainThreadMarker::new().unwrap_or_else(|| fail("main thread", "this is not it"));
    let _ = main;
    for monitor in sb4_look::monitors::enumerate() {
        let headroom = sb4_look::hdr::edr_headroom(&monitor.device);
        println!("screen {} ({}): headroom (most, now) {headroom:?}", monitor.device, monitor.label);
        println!("    the game reads it as {:?}", sb4_look::hdr::screen(&monitor.device));
    }

    let layer = unsafe { CAMetalLayer::new() };
    unsafe {
        layer.setBounds(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 640.0, height: 360.0 } });
        layer.setDrawableSize(CGSize { width: 640.0, height: 360.0 });
        layer.setContentsScale(1.0);
    }
    println!("layer as made:                    {}", describe(&layer));

    let entry = ["/opt/homebrew/lib/libvulkan.1.dylib", "/usr/local/lib/libvulkan.1.dylib"]
        .iter()
        .find_map(|p| unsafe { ash::Entry::load_from(p) }.ok())
        .unwrap_or_else(|| fail("load Vulkan", "no loader"));
    let extensions = [
        ash::khr::surface::NAME.as_ptr(),
        ash::ext::metal_surface::NAME.as_ptr(),
        ash::khr::portability_enumeration::NAME.as_ptr(),
        ash::ext::swapchain_colorspace::NAME.as_ptr(),
        ash::khr::get_physical_device_properties2::NAME.as_ptr(),
    ];
    let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
    let info = vk::InstanceCreateInfo::default()
        .application_info(&app)
        .enabled_extension_names(&extensions)
        .flags(vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR);
    let instance = unsafe { entry.create_instance(&info, None) }.unwrap_or_else(|e| fail("create instance", e));
    let metal = ash::ext::metal_surface::Instance::new(&entry, &instance);
    let pointer = objc2::rc::Retained::as_ptr(&layer).cast::<c_void>();
    let surface = unsafe { metal.create_metal_surface(&vk::MetalSurfaceCreateInfoEXT::default().layer(pointer), None) }
        .unwrap_or_else(|e| fail("create surface", e));
    let surface_fn = ash::khr::surface::Instance::new(&entry, &instance);
    let physical = unsafe { instance.enumerate_physical_devices() }.unwrap_or_default().into_iter().next().unwrap_or_else(|| fail("find a GPU", "none"));
    let formats = unsafe { surface_fn.get_physical_device_surface_formats(physical, surface) }.unwrap_or_default();
    println!("the surface offers:");
    for f in &formats {
        println!("  {:?} / {:?}", f.format, f.color_space);
    }
    let device_extensions = unsafe { instance.enumerate_device_extension_properties(physical) }.unwrap_or_default();
    let has = |name: &CStr| device_extensions.iter().any(|e| unsafe { CStr::from_ptr(e.extension_name.as_ptr()) } == name);
    println!("VK_EXT_hdr_metadata offered: {}", has(ash::ext::hdr_metadata::NAME));
    let mut names = vec![ash::khr::swapchain::NAME.as_ptr()];
    if has(c"VK_KHR_portability_subset") {
        names.push(c"VK_KHR_portability_subset".as_ptr());
    }
    if has(ash::ext::hdr_metadata::NAME) {
        names.push(ash::ext::hdr_metadata::NAME.as_ptr());
    }
    let priorities = [1.0];
    let queue = [vk::DeviceQueueCreateInfo::default().queue_family_index(0).queue_priorities(&priorities)];
    let device = unsafe { instance.create_device(physical, &vk::DeviceCreateInfo::default().queue_create_infos(&queue).enabled_extension_names(&names), None) }
        .unwrap_or_else(|e| fail("create device", e));
    let swapchain_fn = ash::khr::swapchain::Device::new(&instance, &device);
    let caps = unsafe { surface_fn.get_physical_device_surface_capabilities(physical, surface) }.unwrap_or_default();

    for (format, space) in [
        (vk::Format::B8G8R8A8_UNORM, vk::ColorSpaceKHR::SRGB_NONLINEAR),
        (vk::Format::R16G16B16A16_SFLOAT, vk::ColorSpaceKHR::EXTENDED_SRGB_LINEAR_EXT),
        (vk::Format::A2B10G10R10_UNORM_PACK32, vk::ColorSpaceKHR::HDR10_ST2084_EXT),
        (vk::Format::R16G16B16A16_SFLOAT, vk::ColorSpaceKHR::EXTENDED_SRGB_LINEAR_EXT),
        // (And back to SDR: the layer must not keep asking for EDR.)
        (vk::Format::B8G8R8A8_UNORM, vk::ColorSpaceKHR::SRGB_NONLINEAR),
    ] {
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(surface)
            .min_image_count(caps.min_image_count.max(2))
            .image_format(format)
            .image_color_space(space)
            .image_extent(vk::Extent2D { width: 640, height: 360 })
            .image_array_layers(1)
            .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .pre_transform(caps.current_transform)
            .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(true);
        match unsafe { swapchain_fn.create_swapchain(&info, None) } {
            Ok(chain) => {
                println!("swapchain {format:?} / {space:?}:\n    {}", describe(&layer));
                // (A layer holds one at a time.)
                unsafe { swapchain_fn.destroy_swapchain(chain, None) };
                println!("    and after it is destroyed: {}", describe(&layer));
            }
            Err(e) => println!("swapchain {format:?} / {space:?}: {e}"),
        }
    }
    unsafe {
        surface_fn.destroy_surface(surface, None);
        device.destroy_device(None);
        instance.destroy_instance(None);
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("hdr_probe is for macOS: it makes a swapchain on a CAMetalLayer.");
}
