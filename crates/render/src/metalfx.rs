//! Apple's MetalFX temporal upscaler, on a Mac: the counterpart there of DLSS and XeSS, which are
//! Windows programs, made by Apple for its own graphics cards and part of macOS (nothing fetched).
//!
//! MetalFX works on Metal's own objects, and the game draws through Vulkan (MoltenVK, which
//! itself draws through Metal), so the two meet through `VK_EXT_metal_objects`: MoltenVK hands
//! over the Metal device, the `MTLTexture` of each image the upscaler reads and writes, and, for a
//! timeline semaphore made to be one, the `MTLSharedEvent` it is. A picture's work is then three
//! parts, each waiting for the one before: the game's Vulkan commands up to the upscaler
//! (signalling the semaphore's next value), a Metal command buffer that waits for that value, runs
//! MetalFX and signals the value after, and the rest of the picture's Vulkan commands, which wait
//! for that one (see `Renderer::render_pass_now`, where the picture's commands are split). The
//! Metal command buffer goes on a queue of its own, not the one MoltenVK submits the game's to: a
//! buffer that waits for an event holds up those after it on its queue, and the Vulkan work it
//! waits for must never be one of them.
//!
//! What MetalFX is given is what every upscaler is given ([`crate::upscale`]): the picture drawn
//! smaller, its depth (0 near, not reversed), motion vectors in render-target pixels to where a
//! pixel was, this picture's jitter, and whether to forget the pictures before.

use crate::gpu::Gpu;
use ash::vk;
use objc2::rc::Id;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{msg_send, msg_send_id};
use std::collections::HashMap;
use std::ffi::{CStr, c_void};

#[link(name = "MetalFX", kind = "framework")]
unsafe extern "C" {}

/// `vkExportMetalObjectsEXT`, which ash names but does not load.
type ExportMetalObjects = unsafe extern "system" fn(device: vk::Device, info: *mut vk::ExportMetalObjectsInfoEXT<'_>);

const EXPORT_NAME: &CStr = c"vkExportMetalObjectsEXT";

/// The Metal side of the device: its device, its queue, and the shared event the Vulkan and Metal
/// work of a picture wait for each other by.
pub struct Metal {
    export: ExportMetalObjects,
    device: Id<AnyObject>,
    queue: Id<AnyObject>,
    /// The timeline semaphore, and the same as Metal's shared event.
    pub semaphore: vk::Semaphore,
    event: Id<AnyObject>,
    /// The semaphore's last value signalled or asked for.
    value: u64,
}

impl Metal {
    /// The Metal objects behind `gpu`'s device and queue, and a timeline semaphore shared with
    /// Metal. Fails where MoltenVK does not offer them (`VK_EXT_metal_objects`, timeline
    /// semaphores) or MetalFX cannot run on the card.
    pub fn new(gpu: &Gpu) -> Result<Metal, String> {
        if !gpu.metal_objects {
            return Err("MoltenVK does not hand over its Metal objects here (VK_EXT_metal_objects, timeline semaphores)".into());
        }
        let d = &gpu.device;
        // SAFETY: the name is the extension's function, enabled on this device.
        let export = unsafe { gpu.instance.get_device_proc_addr(d.handle(), EXPORT_NAME.as_ptr()) }
            .ok_or("vkExportMetalObjectsEXT is not there")?;
        // SAFETY: the function's own type, as the specification gives it.
        let export: ExportMetalObjects = unsafe { std::mem::transmute(export) };

        let mut device_info = vk::ExportMetalDeviceInfoEXT::default();
        let mut info = vk::ExportMetalObjectsInfoEXT::default().push_next(&mut device_info);
        // SAFETY: the device is alive, and the structure is the one the call fills.
        unsafe { export(d.handle(), &mut info) };
        let device = retain(device_info.mtl_device).ok_or("MoltenVK gave no Metal device")?;
        // SAFETY: a queue of the device's own, kept as long as this.
        let queue: Option<Id<AnyObject>> = unsafe { msg_send_id![&*device, newCommandQueue] };
        let queue = queue.ok_or("Metal made no command queue")?;

        let class = AnyClass::get("MTLFXTemporalScalerDescriptor").ok_or("MetalFX's temporal upscaler is not in this macOS")?;
        // SAFETY: a class method of MetalFX's, with a device that is alive.
        let supported: Bool = unsafe { msg_send![class, supportsDevice: &*device] };
        if !supported.as_bool() {
            return Err("MetalFX's temporal upscaler does not run on this graphics card".into());
        }

        let mut kind = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE).initial_value(0);
        let mut shared = vk::ExportMetalObjectCreateInfoEXT::default().export_object_type(vk::ExportMetalObjectTypeFlagsEXT::METAL_SHARED_EVENT);
        let create = vk::SemaphoreCreateInfo::default().push_next(&mut kind).push_next(&mut shared);
        // SAFETY: a semaphore of the device's, let go of in `destroy`.
        let semaphore = unsafe { d.create_semaphore(&create, None) }.map_err(|e| format!("make the shared semaphore: {e}"))?;
        let mut event_info = vk::ExportMetalSharedEventInfoEXT::default().semaphore(semaphore);
        let mut info = vk::ExportMetalObjectsInfoEXT::default().push_next(&mut event_info);
        // SAFETY: as above, for the semaphore just made.
        unsafe { export(d.handle(), &mut info) };
        let Some(event) = retain(event_info.mtl_shared_event) else {
            // SAFETY: made above and not used.
            unsafe { d.destroy_semaphore(semaphore, None) };
            return Err("MoltenVK gave no shared event for the semaphore".into());
        };
        Ok(Metal { export, device, queue, semaphore, event, value: 0 })
    }

    /// The `MTLTexture` behind `image`, which must stay alive while the texture is used.
    pub fn texture(&self, d: &ash::Device, image: vk::Image) -> Result<Id<AnyObject>, String> {
        let mut texture = vk::ExportMetalTextureInfoEXT::default().image(image).plane(vk::ImageAspectFlags::PLANE_0);
        let mut info = vk::ExportMetalObjectsInfoEXT::default().push_next(&mut texture);
        // SAFETY: the image is alive.
        unsafe { (self.export)(d.handle(), &mut info) };
        retain(texture.mtl_texture.cast()).ok_or_else(|| format!("MoltenVK gave no Metal texture for {image:?}"))
    }

    /// The next two values of the shared semaphore: the one the Vulkan work before the upscaler
    /// signals, and the one the Metal work signals after it.
    /// The last value MetalFX's work signals: once the semaphore reaches it, MetalFX is done with
    /// every picture it was given (0 before the first).
    pub fn last(&self) -> u64 {
        self.value
    }

    pub fn next_values(&mut self) -> (u64, u64) {
        self.value += 2;
        (self.value - 1, self.value)
    }

    /// Signals `signal` from here, once `wait` is reached, for a picture MetalFX could not take:
    /// the picture's commands after it wait for it.
    pub fn signal_from_host(&self, d: &ash::Device, wait: u64, signal: u64) {
        let semaphores = [self.semaphore];
        let values = [wait];
        let info = vk::SemaphoreWaitInfo::default().semaphores(&semaphores).values(&values);
        // SAFETY: a timeline semaphore of the device's; its earlier value was submitted to be
        // signalled, so the wait ends. (Ten seconds are waited at the most, not for ever: a
        // card busy for more than one, with a long pipeline or a heavy picture, had the later
        // value signalled before the earlier was reached, which a timeline may not be, and the
        // commands after let go before those before were done. A device that is lost is not
        // signalled at all.)
        unsafe {
            if matches!(d.wait_semaphores(&info, 10_000_000_000), Err(vk::Result::ERROR_DEVICE_LOST)) {
                return;
            }
            let _ = d.signal_semaphore(&vk::SemaphoreSignalInfo::default().semaphore(self.semaphore).value(signal));
        }
    }

    pub fn destroy(&self, d: &ash::Device) {
        // SAFETY: the semaphore's work is done (the device waited idle before this).
        unsafe { d.destroy_semaphore(self.semaphore, None) };
    }
}

/// Takes a reference of its own to an Objective-C object handed over by MoltenVK.
fn retain(object: *mut c_void) -> Option<Id<AnyObject>> {
    // SAFETY: MoltenVK hands over live objects (or null).
    unsafe { Id::retain(object.cast::<AnyObject>()) }
}

/// The images a picture's upscaling reads and writes.
#[derive(Clone, Copy)]
pub struct Images {
    pub color: vk::Image,
    pub depth: vk::Image,
    pub motion: vk::Image,
    pub reactive: vk::Image,
    pub output: vk::Image,
}

/// A picture to upscale.
#[derive(Clone, Copy)]
pub struct Job {
    pub images: Images,
    /// The jitter, a part of a pixel across and down, as [`crate::upscale::jitter`] gives it.
    pub jitter: [f32; 2],
    pub reset: bool,
}

/// MetalFX's upscaler for one pair of sizes, and the textures of the images it was last given.
pub struct Scaler {
    scaler: Id<AnyObject>,
    textures: HashMap<vk::Image, Id<AnyObject>>,
    pub input: vk::Extent2D,
    pub output: vk::Extent2D,
    /// Whether the scaler takes a reactive mask (macOS 15 and later).
    reactive: bool,
}

impl Scaler {
    /// MetalFX's temporal upscaler for pictures drawn at `input` and shown at `output`, made for
    /// the formats of the images in `images`.
    pub fn new(metal: &Metal, d: &ash::Device, images: &Images, input: vk::Extent2D, output: vk::Extent2D) -> Result<Scaler, String> {
        let mut textures = HashMap::new();
        for image in [images.color, images.depth, images.motion, images.reactive, images.output] {
            textures.insert(image, metal.texture(d, image)?);
        }
        let format = |image: vk::Image| -> usize {
            // SAFETY: a texture just exported, alive.
            unsafe { msg_send![&*textures[&image], pixelFormat] }
        };
        let class = AnyClass::get("MTLFXTemporalScalerDescriptor").ok_or("MetalFX's temporal upscaler is not in this macOS")?;
        // SAFETY: MetalFX's descriptor, set up by its documented properties, and made into a
        // scaler for the device that is alive.
        let scaler = unsafe {
            let descriptor: Id<AnyObject> = msg_send_id![class, new];
            let _: () = msg_send![&*descriptor, setColorTextureFormat: format(images.color)];
            let _: () = msg_send![&*descriptor, setDepthTextureFormat: format(images.depth)];
            let _: () = msg_send![&*descriptor, setMotionTextureFormat: format(images.motion)];
            let _: () = msg_send![&*descriptor, setOutputTextureFormat: format(images.output)];
            let _: () = msg_send![&*descriptor, setInputWidth: input.width as usize];
            let _: () = msg_send![&*descriptor, setInputHeight: input.height as usize];
            let _: () = msg_send![&*descriptor, setOutputWidth: output.width as usize];
            let _: () = msg_send![&*descriptor, setOutputHeight: output.height as usize];
            // (The picture's exposure is the game's own: 1, as with the other upscalers.)
            let _: () = msg_send![&*descriptor, setAutoExposureEnabled: Bool::NO];
            // (Objective-C's own yes or no, which on an Intel Mac is not Rust's `bool`.)
            let responds: Bool = msg_send![&*descriptor, respondsToSelector: objc2::sel!(setReactiveMaskTextureEnabled:)];
            let reactive = responds.as_bool();
            if reactive {
                let _: () = msg_send![&*descriptor, setReactiveMaskTextureEnabled: Bool::YES];
                let _: () = msg_send![&*descriptor, setReactiveMaskTextureFormat: format(images.reactive)];
            }
            let made: Option<Id<AnyObject>> = msg_send_id![&*descriptor, newTemporalScalerWithDevice: &*metal.device];
            (made, reactive)
        };
        let (Some(scaler), reactive) = scaler else { return Err("MetalFX made no upscaler for these sizes and formats".into()) };
        // Each texture made for what MetalFX does with it (MoltenVK gives a texture the uses of its
        // image's Vulkan usage): said, not found out from Metal's validation.
        let needs = [
            ("colour", images.color, objc2::sel!(colorTextureUsage)),
            ("depth", images.depth, objc2::sel!(depthTextureUsage)),
            ("motion", images.motion, objc2::sel!(motionTextureUsage)),
            ("output", images.output, objc2::sel!(outputTextureUsage)),
        ];
        for (what, image, selector) in needs {
            // SAFETY: property reads of the scaler and of a texture that is alive.
            let (needed, has): (usize, usize) = unsafe {
                let needed: usize = objc2::runtime::MessageReceiver::send_message(&*scaler, selector, ());
                (needed, msg_send![&*textures[&image], usage])
            };
            if has & needed != needed {
                return Err(format!("the {what} image is not made for what MetalFX does with it (Metal usage {has:#x}, needs {needed:#x})"));
            }
        }
        Ok(Scaler { scaler, textures, input, output, reactive })
    }

    /// Whether this scaler was made for these sizes. (Images made again come with new sizes, and
    /// the upscaler makes its scaler again then, with their textures: see `Upscale::start_engine`.)
    pub fn fits(&self, input: vk::Extent2D, output: vk::Extent2D) -> bool {
        self.input == input && self.output == output
    }

    fn texture(&mut self, metal: &Metal, d: &ash::Device, image: vk::Image) -> Result<*const AnyObject, String> {
        if !self.textures.contains_key(&image) {
            self.textures.insert(image, metal.texture(d, image)?);
        }
        Ok(Id::as_ptr(&self.textures[&image]))
    }

    /// Encodes `job` into a Metal command buffer on the game's queue that waits for the shared
    /// semaphore to reach `wait`, and signals `signal` when MetalFX is done, and commits it.
    ///
    /// In a pool of its own: Metal hands out its command buffer (and what MetalFX makes for it)
    /// to be let go of with the pool round it, which outside is the window system's.
    pub fn encode(&mut self, metal: &Metal, d: &ash::Device, job: &Job, wait: u64, signal: u64) -> Result<(), String> {
        objc2::rc::autoreleasepool(|_| self.encode_job(metal, d, job, wait, signal))
    }

    fn encode_job(&mut self, metal: &Metal, d: &ash::Device, job: &Job, wait: u64, signal: u64) -> Result<(), String> {
        let images = job.images;
        let [color, depth, motion, reactive, output] =
            [images.color, images.depth, images.motion, images.reactive, images.output].map(|image| self.texture(metal, d, image));
        let (color, depth, motion, reactive, output) = (color?, depth?, motion?, reactive?, output?);
        // SAFETY: the scaler, textures, queue and event are alive; the textures' images are held
        // in the layouts the upscaler gives a kit, which Metal does not have; MetalFX's
        // properties are set as documented before it is encoded.
        unsafe {
            let s = &*self.scaler;
            let _: () = msg_send![s, setColorTexture: color];
            let _: () = msg_send![s, setDepthTexture: depth];
            let _: () = msg_send![s, setMotionTexture: motion];
            let _: () = msg_send![s, setOutputTexture: output];
            if self.reactive {
                let _: () = msg_send![s, setReactiveMaskTexture: reactive];
            }
            let _: () = msg_send![s, setInputContentWidth: self.input.width as usize];
            let _: () = msg_send![s, setInputContentHeight: self.input.height as usize];
            // The jitter in pixels, as FSR takes it. (Given the other way round, the picture came
            // out soft: the castle's roof tiles and railings in the opening blurred, measured.)
            let _: () = msg_send![s, setJitterOffsetX: job.jitter[0]];
            let _: () = msg_send![s, setJitterOffsetY: job.jitter[1]];
            // Motion in render-target pixels already.
            let _: () = msg_send![s, setMotionVectorScaleX: 1.0f32];
            let _: () = msg_send![s, setMotionVectorScaleY: 1.0f32];
            let _: () = msg_send![s, setDepthReversed: Bool::NO];
            let _: () = msg_send![s, setReset: Bool::new(job.reset)];
            let buffer: Option<Id<AnyObject>> = msg_send_id![&*metal.queue, commandBuffer];
            let buffer = buffer.ok_or("Metal gave no command buffer")?;
            let _: () = msg_send![&*buffer, encodeWaitForEvent: &*metal.event, value: wait];
            let _: () = msg_send![s, encodeToCommandBuffer: &*buffer];
            let _: () = msg_send![&*buffer, encodeSignalEvent: &*metal.event, value: signal];
            let _: () = msg_send![&*buffer, commit];
        }
        Ok(())
    }
}
