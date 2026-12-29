//! AMD FSR 3.1's temporal upscaler, run by the renderer itself: the passes of AMD's FidelityFX
//! SDK (MIT licence) written again as compute shaders (`shaders/fsr.wgsl`, whose header carries
//! AMD's notice and says what differs), so that FSR works on any Vulkan 1.3 card with nothing
//! fetched: on Linux and macOS, where AMD's program is a Windows one, and on Windows where the
//! kit was not.
//!
//! It takes what the kit is given ([`crate::upscale`]): the picture drawn smaller, depth (0 near
//! to 1 far), motion vectors in render-target pixels (to where a pixel was, without the
//! picture's jitter), the mask of how little to trust the pictures before, the jitter and the
//! camera. The picture is the game's signal, gamma encoded: it is made linear on load and encoded
//! again on output (`flags`).
//!
//! Each picture runs: prepare inputs (dilated depth and motion, the previous nearest depth,
//! farthest depth, luma), the farthest depth at half size, the shading change pyramid and pass
//! (where light changed, not things), reactivity (disocclusion, motion divergence, how long a
//! pixel has been followed, thin features to lock), luma instability, accumulate (the Lanczos
//! upsample, the history reprojected and kept within the box of what was drawn, locks) and, where
//! asked, RCAS. Every working image is kept in `GENERAL`; the inputs are read as the renderer
//! leaves them for a kit, and the output is written in `GENERAL`.

use crate::gpu::{Allocator, Arena, Gpu, Image};
use crate::upscale::Camera;
use ash::vk;
use std::cell::Cell;

static SHADER: &[u8] = include_bytes!("../shaders/fsr.spv");
static SHADER16: &[u8] = include_bytes!("../shaders/fsr16.spv");

/// The game's units in metres, about a centimetre (as the kit is told).
const VIEW_TO_METERS: f32 = 0.01;

/// Push constants of the shaders (`Params` in `fsr.wgsl`).
#[repr(C)]
#[derive(Clone, Copy)]
struct Params {
    render: [i32; 2],
    prev_render: [i32; 2],
    upscale: [i32; 2],
    prev_upscale: [i32; 2],
    jitter: [f32; 2],
    prev_jitter: [f32; 2],
    depth_a: f32,
    depth_b: f32,
    jitter_phases: f32,
    frame_index: f32,
    exposure: f32,
    view_to_meters: f32,
    sharp: f32,
    flags: u32,
}

/// The input is the game's signal, gamma encoded (`FLAG_ENCODED` in the shader).
const FLAG_ENCODED: u32 = 1;

/// What a pass binds: its entry point's name and the bindings its shader uses (the numbers of
/// `fsr.wgsl`).
struct PassSpec {
    entry: &'static std::ffi::CStr,
    bindings: &'static [u32],
}

const PREPARE_INPUTS: usize = 0;
const FAR_MIP1: usize = 1;
const SHADING_PYRAMID: usize = 2;
const SHADING_CHANGE: usize = 3;
const PREPARE_REACTIVITY: usize = 4;
const LUMA_INSTABILITY: usize = 5;
const ACCUMULATE: usize = 6;
const RCAS: usize = 7;

const PASSES: [PassSpec; 8] = [
    PassSpec { entry: c"prepare_inputs", bindings: &[0, 1, 2, 7, 24, 25, 26, 27] },
    PassSpec { entry: c"far_mip1", bindings: &[19, 28] },
    PassSpec { entry: c"shading_pyramid", bindings: &[5, 8, 9, 29, 30, 31] },
    PassSpec { entry: c"shading_change", bindings: &[4, 11, 32] },
    PassSpec { entry: c"prepare_reactivity", bindings: &[3, 4, 5, 6, 7, 8, 12, 14, 33, 34, 35] },
    PassSpec { entry: c"luma_instability", bindings: &[0, 4, 5, 8, 13, 16, 36, 37, 40] },
    PassSpec { entry: c"accumulate", bindings: &[0, 4, 5, 10, 13, 15, 17, 18, 21, 38, 39] },
    PassSpec { entry: c"rcas", bindings: &[20, 39] },
];

/// The bindings that are samplers, storage buffers and storage images; the others are sampled
/// images.
fn descriptor_type(binding: u32) -> vk::DescriptorType {
    match binding {
        4 => vk::DescriptorType::SAMPLER,
        7 => vk::DescriptorType::STORAGE_BUFFER,
        24.. => vk::DescriptorType::STORAGE_IMAGE,
        _ => vk::DescriptorType::SAMPLED_IMAGE,
    }
}

struct Pass {
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
}

/// The pipelines, made once for a format of the picture it writes.
pub(crate) struct Passes {
    shader: vk::ShaderModule,
    sampler: vk::Sampler,
    passes: Vec<Pass>,
    push: ash::khr::push_descriptor::Device,
    /// The format of the picture it writes.
    pub format: vk::Format,
}

/// What the working images are made in: each is `(format, size, levels)`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Size {
    Render,
    Half,
    Upscale,
}

const DIL_MOTION: usize = 0;
const DIL_DEPTH: usize = 1;
const FAR: usize = 2;
const FAR_HALF: usize = 3;
const SPD: usize = 4;
const SHADING: usize = 5;
const DIL_REACT: usize = 6;
const INSTAB: usize = 7;
const NEW_LOCKS: usize = 8;
/// Each of these is two, one the picture before's (see [`Context::parity`]).
const CUR_LUMA: usize = 9;
const ACCUM: usize = 11;
const LUMA_HIST: usize = 13;
const HIST: usize = 15;
/// The picture drawn, decoded once a pixel for `accumulate`'s nine reads of each.
const PREPARED: usize = 17;
const IMAGES: usize = 18;

const IMAGE_KINDS: [(vk::Format, Size, u32); IMAGES] = [
    (vk::Format::R16G16_SFLOAT, Size::Render, 1),
    (vk::Format::R32_SFLOAT, Size::Render, 1),
    (vk::Format::R16_SFLOAT, Size::Render, 1),
    (vk::Format::R16_SFLOAT, Size::Half, 1),
    (vk::Format::R16G16_SFLOAT, Size::Half, 3),
    (vk::Format::R8_UNORM, Size::Half, 1),
    (vk::Format::R8G8B8A8_UNORM, Size::Render, 1),
    (vk::Format::R16_SFLOAT, Size::Render, 1),
    (vk::Format::R8_UNORM, Size::Upscale, 1),
    (vk::Format::R16_SFLOAT, Size::Render, 1),
    (vk::Format::R16_SFLOAT, Size::Render, 1),
    (vk::Format::R8_UNORM, Size::Render, 1),
    (vk::Format::R8_UNORM, Size::Render, 1),
    (vk::Format::R16G16B16A16_SFLOAT, Size::Render, 1),
    (vk::Format::R16G16B16A16_SFLOAT, Size::Render, 1),
    (vk::Format::R16G16B16A16_SFLOAT, Size::Upscale, 1),
    (vk::Format::R16G16B16A16_SFLOAT, Size::Upscale, 1),
    (vk::Format::R16G16B16A16_SFLOAT, Size::Render, 1),
];

/// An upscaler made for one pair of sizes: its working images, and what it keeps from one
/// picture to the next.
pub(crate) struct Context {
    render: vk::Extent2D,
    upscale: vk::Extent2D,
    images: Vec<Image>,
    /// The levels of the shading change pyramid, each as an image of its own for writing.
    spd_levels: [vk::ImageView; 3],
    /// The previous picture's nearest depth, a word a pixel.
    recon: Arena,
    /// Which of each pair of images is this picture's (the other is the picture before's).
    parity: Cell<usize>,
    /// How many pictures since the pictures before were forgotten.
    pictures: Cell<u32>,
    /// The picture before's jitter.
    prev_jitter: Cell<[f32; 2]>,
    /// Every image is made ready (laid out, cleared) before its first picture.
    fresh: Cell<bool>,
}

/// What one picture is made from: the render target's images as a kit is given them (ready to
/// be sampled in compute shaders), and the output, ready to be written.
pub(crate) struct Frame {
    pub color: vk::ImageView,
    pub depth: vk::ImageView,
    pub motion: vk::ImageView,
    pub reactive: vk::ImageView,
    pub output: vk::ImageView,
    pub jitter: [f32; 2],
    /// How many pictures the jitter takes to come round.
    pub phases: u32,
    pub reset: bool,
    pub camera: Camera,
    /// RCAS's sharpness, 0 to 1 (none: left out).
    pub sharpness: Option<f32>,
}

fn half(e: vk::Extent2D) -> vk::Extent2D {
    vk::Extent2D { width: (e.width / 2).max(1), height: (e.height / 2).max(1) }
}

/// Whether the card can run the passes: compute shaders write the working images' formats.
pub(crate) fn supported(gpu: &Gpu, output: vk::Format) -> Result<(), String> {
    if !gpu.storage_extended_formats {
        return Err("this graphics card cannot write 16-bit and single-channel images from compute shaders".into());
    }
    let both = vk::FormatFeatureFlags::STORAGE_IMAGE | vk::FormatFeatureFlags::SAMPLED_IMAGE;
    for (format, _, _) in IMAGE_KINDS {
        if !gpu.format_has(format, both) {
            return Err(format!("this graphics card cannot use {format:?} images in compute shaders"));
        }
    }
    if !matches!(output, vk::Format::R8G8B8A8_UNORM | vk::Format::R16G16B16A16_SFLOAT) || !gpu.format_has(output, vk::FormatFeatureFlags::STORAGE_IMAGE) {
        return Err(format!("this graphics card cannot write {output:?} pictures from compute shaders"));
    }
    Ok(())
}

/// Whether the card can run the passes at all, for either picture they write (what the settings
/// menu asks to offer FSR or not, and the renderer to take it up). A card that cannot is told
/// of in words, and the game is drawn at the window's own size, not smaller and stretched.
pub(crate) fn runs_here(gpu: &Gpu) -> Result<(), String> {
    supported(gpu, vk::Format::R8G8B8A8_UNORM)?;
    supported(gpu, vk::Format::R16G16B16A16_SFLOAT)
}

/// The passes' one sampler: bilinear, clamped at the edges, with every level reachable, as AMD's
/// Vulkan backend makes its samplers. The shading change pass reads the pyramid's levels 1 and 2
/// through it, which a sampler's default `maxLod` of 0 clamps to level 0: the change then reached
/// only the pixels it was found in, and the history just round a light that changed was kept.
fn sampler_info() -> vk::SamplerCreateInfo<'static> {
    let clamp = vk::SamplerAddressMode::CLAMP_TO_EDGE;
    vk::SamplerCreateInfo::default()
        .mag_filter(vk::Filter::LINEAR)
        .min_filter(vk::Filter::LINEAR)
        .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
        .address_mode_u(clamp)
        .address_mode_v(clamp)
        .address_mode_w(clamp)
        .min_lod(0.0)
        .max_lod(vk::LOD_CLAMP_NONE)
}

/// The least a picture is drawn at, across and down: the shading change pyramid has three levels
/// of the half size picture, which a smaller one has no room for (an image has at most as many
/// levels as its larger side has bits).
const LEAST_SIZE: u32 = 8;

impl Passes {
    /// Makes the pipelines of passes that write pictures of `format` (8 bits, or 16-bit floats).
    pub(crate) fn new(gpu: &Gpu, format: vk::Format) -> Result<Passes, String> {
        supported(gpu, format)?;
        let d = &gpu.device;
        let bytes = if format == vk::Format::R8G8B8A8_UNORM { SHADER } else { SHADER16 };
        let code = ash::util::read_spv(&mut std::io::Cursor::new(bytes)).map_err(|e| format!("read the FSR shaders: {e}"))?;
        let shader = unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) }.map_err(|e| format!("create the FSR shaders: {e}"))?;
        let mut made = Passes { shader, sampler: vk::Sampler::null(), passes: Vec::new(), push: gpu.push_fn.clone(), format };
        match made.make(gpu) {
            Ok(()) => Ok(made),
            Err(e) => {
                made.destroy(d);
                Err(e)
            }
        }
    }

    fn make(&mut self, gpu: &Gpu) -> Result<(), String> {
        let d = &gpu.device;
        self.sampler = unsafe { d.create_sampler(&sampler_info(), None) }.map_err(|e| format!("create the FSR sampler: {e}"))?;
        let compute = vk::ShaderStageFlags::COMPUTE;
        for spec in &PASSES {
            let bindings: Vec<_> = spec
                .bindings
                .iter()
                .map(|&n| vk::DescriptorSetLayoutBinding::default().binding(n).descriptor_type(descriptor_type(n)).descriptor_count(1).stage_flags(compute))
                .collect();
            let pushed = vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR;
            let set_layout = unsafe { d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(pushed).bindings(&bindings), None) }
                .map_err(|e| format!("create an FSR descriptor set layout: {e}"))?;
            let mut pass = Pass { set_layout, layout: vk::PipelineLayout::null(), pipeline: vk::Pipeline::null() };
            let ranges = [vk::PushConstantRange::default().stage_flags(compute).size(size_of::<Params>() as u32)];
            let set_layouts = [set_layout];
            match unsafe { d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts).push_constant_ranges(&ranges), None) } {
                Ok(layout) => pass.layout = layout,
                Err(e) => {
                    self.passes.push(pass);
                    return Err(format!("create an FSR pipeline layout: {e}"));
                }
            }
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(compute).module(self.shader).name(spec.entry);
            let info = vk::ComputePipelineCreateInfo::default().stage(stage).layout(pass.layout);
            let made = unsafe { d.create_compute_pipelines(gpu.pipeline_cache(), &[info], None) };
            match made {
                Ok(pipelines) => pass.pipeline = pipelines[0],
                Err((_, e)) => {
                    self.passes.push(pass);
                    return Err(format!("create the FSR pass {}: {e}", spec.entry.to_string_lossy()));
                }
            }
            self.passes.push(pass);
        }
        Ok(())
    }

    /// Lets go of the pipelines, with the GPU done with them.
    pub(crate) fn destroy(&mut self, d: &ash::Device) {
        unsafe {
            for pass in self.passes.drain(..) {
                if pass.pipeline != vk::Pipeline::null() {
                    d.destroy_pipeline(pass.pipeline, None);
                }
                if pass.layout != vk::PipelineLayout::null() {
                    d.destroy_pipeline_layout(pass.layout, None);
                }
                d.destroy_descriptor_set_layout(pass.set_layout, None);
            }
            if self.sampler != vk::Sampler::null() {
                d.destroy_sampler(self.sampler, None);
            }
            d.destroy_shader_module(self.shader, None);
        }
    }
}

impl Context {
    /// Makes the working images for pictures drawn at `render` and shown at `upscale`.
    pub(crate) fn new(gpu: &Gpu, alloc: &mut Allocator, render: vk::Extent2D, upscale: vk::Extent2D) -> Result<Context, String> {
        use vk::ImageUsageFlags as U;
        if render.width < LEAST_SIZE || render.height < LEAST_SIZE {
            return Err(format!("{}x{} is too small a picture for it", render.width, render.height));
        }
        let usage = U::STORAGE | U::SAMPLED | U::TRANSFER_DST;
        let mut images: Vec<Image> = Vec::with_capacity(IMAGES);
        let undo = |images: &[Image], alloc: &mut Allocator| {
            for image in images {
                gpu.destroy_image(alloc, image);
            }
        };
        for &(format, size, levels) in &IMAGE_KINDS {
            let extent = match size {
                Size::Render => render,
                Size::Half => half(render),
                Size::Upscale => upscale,
            };
            match gpu.create_image(alloc, format, extent, levels, usage, vk::ImageAspectFlags::COLOR) {
                Ok(image) => images.push(image),
                Err(e) => {
                    undo(&images, alloc);
                    return Err(e);
                }
            }
        }
        let mut spd_levels = [vk::ImageView::null(); 3];
        for (level, view) in spd_levels.iter_mut().enumerate() {
            let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).base_mip_level(level as u32).level_count(1).layer_count(1);
            let info = vk::ImageViewCreateInfo::default().image(images[SPD].image).view_type(vk::ImageViewType::TYPE_2D).format(images[SPD].format).subresource_range(range);
            match unsafe { gpu.device.create_image_view(&info, None) } {
                Ok(made) => *view = made,
                Err(e) => {
                    for made in spd_levels.iter().filter(|v| **v != vk::ImageView::null()) {
                        unsafe { gpu.device.destroy_image_view(*made, None) };
                    }
                    undo(&images, alloc);
                    return Err(format!("create a view of the FSR shading pyramid: {e}"));
                }
            }
        }
        let recon = match gpu.create_arena(u64::from(render.width) * u64::from(render.height), 4, vk::BufferUsageFlags::STORAGE_BUFFER) {
            Ok(recon) => recon,
            Err(e) => {
                for made in spd_levels {
                    unsafe { gpu.device.destroy_image_view(made, None) };
                }
                undo(&images, alloc);
                return Err(e.to_string());
            }
        };
        Ok(Context { render, upscale, images, spd_levels, recon, parity: Cell::new(0), pictures: Cell::new(0), prev_jitter: Cell::new([0.0; 2]), fresh: Cell::new(true) })
    }

    /// Lets go of the images, with the GPU done with them.
    pub(crate) fn destroy(self, gpu: &Gpu, alloc: &mut Allocator) {
        for view in self.spd_levels {
            unsafe { gpu.device.destroy_image_view(view, None) };
        }
        for image in &self.images {
            gpu.destroy_image(alloc, image);
        }
        gpu.destroy_arena(&self.recon);
    }

    fn now(&self, pair: usize) -> &Image {
        &self.images[pair + self.parity.get()]
    }

    fn before(&self, pair: usize) -> &Image {
        &self.images[pair + 1 - self.parity.get()]
    }

    /// Records the upscaling of one picture. The inputs are ready to be sampled in compute
    /// shaders (`SHADER_READ_ONLY_OPTIMAL`), the output ready to be written (`GENERAL`); both are
    /// left so.
    pub(crate) fn dispatch(&self, passes: &Passes, d: &ash::Device, cmd: vk::CommandBuffer, frame: &Frame) {
        // The picture before's passes (and the frames before) are done with what these write.
        let everything = [vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER | vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)];
        unsafe { d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&everything)) };
        let reset = frame.reset || self.fresh.get();
        if self.fresh.get() {
            self.make_ready(d, cmd);
        }
        if reset {
            self.pictures.set(0);
            self.prev_jitter.set(frame.jitter);
        }
        self.parity.set(1 - self.parity.get());
        let render = [self.render.width as i32, self.render.height as i32];
        let upscale = [self.upscale.width as i32, self.upscale.height as i32];
        let (near, far) = (frame.camera.near, frame.camera.far);
        let params = Params {
            render,
            prev_render: render,
            upscale,
            prev_upscale: upscale,
            jitter: frame.jitter,
            prev_jitter: self.prev_jitter.get(),
            depth_a: far / (far - near),
            depth_b: -near * far / (far - near),
            jitter_phases: frame.phases as f32,
            frame_index: self.pictures.get() as f32,
            exposure: 1.0,
            view_to_meters: VIEW_TO_METERS,
            sharp: frame.sharpness.map_or(0.0, |s| (-(2.0 - 2.0 * s.clamp(0.0, 1.0))).exp2()),
            flags: FLAG_ENCODED,
        };
        if reset {
            self.clear_history(d, cmd);
        }
        // The previous nearest depth starts at the far plane, and the locks at none.
        unsafe {
            d.cmd_fill_buffer(cmd, self.recon.buffer, 0, vk::WHOLE_SIZE, 1.0f32.to_bits());
            let range = [vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1)];
            d.cmd_clear_color_image(cmd, self.images[NEW_LOCKS].image, vk::ImageLayout::GENERAL, &vk::ClearColorValue { float32: [0.0; 4] }, &range);
        }
        wait(d, cmd, true);

        let groups = |e: vk::Extent2D| [e.width.div_ceil(8), e.height.div_ceil(8)];
        let (render_groups, half_groups, upscale_groups) = (groups(self.render), groups(half(self.render)), groups(self.upscale));
        self.run(passes, d, cmd, frame, &params, PREPARE_INPUTS, render_groups);
        wait(d, cmd, false);
        self.run(passes, d, cmd, frame, &params, FAR_MIP1, half_groups);
        self.run(passes, d, cmd, frame, &params, SHADING_PYRAMID, half_groups);
        wait(d, cmd, false);
        self.run(passes, d, cmd, frame, &params, SHADING_CHANGE, half_groups);
        wait(d, cmd, false);
        self.run(passes, d, cmd, frame, &params, PREPARE_REACTIVITY, render_groups);
        wait(d, cmd, false);
        self.run(passes, d, cmd, frame, &params, LUMA_INSTABILITY, render_groups);
        wait(d, cmd, false);
        self.run(passes, d, cmd, frame, &params, ACCUMULATE, upscale_groups);
        if frame.sharpness.is_some() {
            wait(d, cmd, false);
            self.run(passes, d, cmd, frame, &params, RCAS, upscale_groups);
        }
        self.prev_jitter.set(frame.jitter);
        self.pictures.set(self.pictures.get().saturating_add(1));
    }

    /// Lays out every image in `GENERAL` and clears them, before the first picture.
    fn make_ready(&self, d: &ash::Device, cmd: vk::CommandBuffer) {
        let none = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::NONE, vk::AccessFlags2::NONE);
        let ready = (vk::ImageLayout::GENERAL, vk::PipelineStageFlags2::ALL_TRANSFER | vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::TRANSFER_WRITE | vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE);
        for chunk in self.images.chunks(8) {
            let transitions: Vec<_> = chunk.iter().map(|i| (i.image, vk::ImageAspectFlags::COLOR, none, ready)).collect();
            crate::gpu::barriers(d, cmd, &transitions);
        }
        let range = [vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(vk::REMAINING_MIP_LEVELS).layer_count(1)];
        for image in &self.images {
            unsafe { d.cmd_clear_color_image(cmd, image.image, vk::ImageLayout::GENERAL, &vk::ClearColorValue { float32: [0.0; 4] }, &range) };
        }
        self.fresh.set(false);
    }

    /// Forgets the pictures before: the images kept from one picture to the next are cleared.
    fn clear_history(&self, d: &ash::Device, cmd: vk::CommandBuffer) {
        let range = [vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1)];
        for pair in [CUR_LUMA, ACCUM, LUMA_HIST, HIST] {
            for image in &self.images[pair..pair + 2] {
                unsafe { d.cmd_clear_color_image(cmd, image.image, vk::ImageLayout::GENERAL, &vk::ClearColorValue { float32: [0.0; 4] }, &range) };
            }
        }
    }

    /// Records one pass: its bindings pushed, its constants, its groups.
    #[allow(clippy::too_many_arguments)]
    fn run(&self, passes: &Passes, d: &ash::Device, cmd: vk::CommandBuffer, frame: &Frame, params: &Params, which: usize, groups: [u32; 2]) {
        let spec = &PASSES[which];
        let pass = &passes.passes[which];
        let general = vk::ImageLayout::GENERAL;
        let read_only = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
        let image = |view: vk::ImageView, layout| vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: view, image_layout: layout };
        let internal = |i: &Image| image(i.view, general);
        let level = |n: usize| image(self.spd_levels[n], general);
        let infos: Vec<vk::DescriptorImageInfo> = spec
            .bindings
            .iter()
            .map(|&binding| match binding {
                0 => image(frame.color, read_only),
                1 => image(frame.depth, read_only),
                2 => image(frame.motion, read_only),
                3 => image(frame.reactive, read_only),
                4 => vk::DescriptorImageInfo { sampler: passes.sampler, image_view: vk::ImageView::null(), image_layout: vk::ImageLayout::UNDEFINED },
                5 | 24 => internal(&self.images[DIL_MOTION]),
                6 | 25 => internal(&self.images[DIL_DEPTH]),
                7 => vk::DescriptorImageInfo::default(),
                8 => internal(self.now(CUR_LUMA)),
                9 => internal(self.before(CUR_LUMA)),
                10 | 28 => internal(&self.images[FAR_HALF]),
                11 => internal(&self.images[SPD]),
                12 | 32 => internal(&self.images[SHADING]),
                13 | 33 => internal(&self.images[DIL_REACT]),
                14 => internal(self.before(ACCUM)),
                15 | 36 => internal(&self.images[INSTAB]),
                16 => internal(self.before(LUMA_HIST)),
                17 => internal(self.before(HIST)),
                18 | 35 => internal(&self.images[NEW_LOCKS]),
                19 | 27 => internal(&self.images[FAR]),
                20 | 38 => internal(self.now(HIST)),
                21 | 40 => internal(&self.images[PREPARED]),
                26 => internal(self.now(CUR_LUMA)),
                29 => level(0),
                30 => level(1),
                31 => level(2),
                34 => internal(self.now(ACCUM)),
                37 => internal(self.now(LUMA_HIST)),
                39 => image(frame.output, general),
                other => unreachable!("FSR binding {other}"),
            })
            .collect();
        let buffer = [vk::DescriptorBufferInfo { buffer: self.recon.buffer, offset: 0, range: vk::WHOLE_SIZE }];
        let writes: Vec<vk::WriteDescriptorSet> = spec
            .bindings
            .iter()
            .zip(&infos)
            .map(|(&binding, info)| {
                let write = vk::WriteDescriptorSet::default().dst_binding(binding).descriptor_type(descriptor_type(binding));
                if binding == 7 { write.buffer_info(&buffer) } else { write.image_info(std::slice::from_ref(info)) }
            })
            .collect();
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts((params as *const Params).cast(), size_of::<Params>()) };
        unsafe {
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pass.pipeline);
            passes.push.cmd_push_descriptor_set(cmd, vk::PipelineBindPoint::COMPUTE, pass.layout, 0, &writes);
            d.cmd_push_constants(cmd, pass.layout, vk::ShaderStageFlags::COMPUTE, 0, bytes);
            d.cmd_dispatch(cmd, groups[0], groups[1], 1);
        }
    }
}

/// Makes what the passes before wrote (or the transfers, `transfers`) visible to the next.
fn wait(d: &ash::Device, cmd: vk::CommandBuffer, transfers: bool) {
    let stages = if transfers { vk::PipelineStageFlags2::ALL_TRANSFER | vk::PipelineStageFlags2::COMPUTE_SHADER } else { vk::PipelineStageFlags2::COMPUTE_SHADER };
    let writes = if transfers { vk::AccessFlags2::TRANSFER_WRITE | vk::AccessFlags2::SHADER_WRITE } else { vk::AccessFlags2::SHADER_WRITE };
    let barrier = [vk::MemoryBarrier2::default()
        .src_stage_mask(stages)
        .src_access_mask(writes)
        .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
        .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE)];
    unsafe { d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&barrier)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_constants_fit_what_every_card_takes() {
        assert!(size_of::<Params>() <= 128);
        assert_eq!(size_of::<Params>() % 4, 0);
    }

    #[test]
    fn every_binding_of_a_pass_is_told_what_it_is() {
        for spec in &PASSES {
            let mut seen = spec.bindings.to_vec();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen.len(), spec.bindings.len(), "{} binds one twice", spec.entry.to_string_lossy());
        }
        assert_eq!(descriptor_type(4), vk::DescriptorType::SAMPLER);
        assert_eq!(descriptor_type(7), vk::DescriptorType::STORAGE_BUFFER);
        assert_eq!(descriptor_type(39), vk::DescriptorType::STORAGE_IMAGE);
        assert_eq!(descriptor_type(11), vk::DescriptorType::SAMPLED_IMAGE);
    }

    /// What every Vulkan device must allow a compute shader (the least its limits may be, which
    /// MoltenVK's are near: 8 storage images and 31 textures a stage on a Mac), and a push descriptor
    /// set at the least the extension allows.
    #[test]
    fn no_pass_binds_more_than_the_least_limits_allow() {
        for spec in &PASSES {
            let count = |kind: vk::DescriptorType| spec.bindings.iter().filter(|&&b| descriptor_type(b) == kind).count();
            let name = spec.entry.to_string_lossy();
            assert!(count(vk::DescriptorType::STORAGE_IMAGE) <= 4, "{name}: storage images");
            assert!(count(vk::DescriptorType::SAMPLED_IMAGE) <= 16, "{name}: sampled images");
            assert!(count(vk::DescriptorType::SAMPLER) <= 16, "{name}: samplers");
            assert!(count(vk::DescriptorType::STORAGE_BUFFER) <= 4, "{name}: storage buffers");
            assert!(spec.bindings.len() <= 32, "{name}: push descriptors");
        }
    }

    /// The shading change pass samples the pyramid's levels 0 to 2 (`textureSampleLevel` in
    /// `shading_change`), so the sampler must not clamp the level below 2.
    #[test]
    fn the_sampler_reaches_every_level_of_the_shading_pyramid() {
        let info = sampler_info();
        let levels = IMAGE_KINDS[SPD].2;
        assert!(info.min_lod == 0.0 && info.max_lod >= (levels - 1) as f32, "levels {} to {}", info.min_lod, info.max_lod);
        assert_eq!(info.mipmap_mode, vk::SamplerMipmapMode::NEAREST);
    }

    #[test]
    fn the_depth_maps_to_the_view_distance_at_both_planes() {
        let (near, far) = (10.0f32, 100_000.0f32);
        let (a, b) = (far / (far - near), -near * far / (far - near));
        assert!((b / (0.0 - a) - near).abs() < 1e-3);
        assert!((b / (1.0 - a) - far).abs() / far < 1e-4);
    }
}
