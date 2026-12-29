//! With AMD FSR 4: the pass that keeps what stands still in its picture from flickering (see
//! `shaders/steady.wgsl`), and the two pictures it goes by: the last it made, and the one it makes.

use crate::gpu::{Allocator, Gpu, Image, barrier, vk_err};
use ash::vk;

static SHADER: &[u8] = include_bytes!("../shaders/steady.spv");

/// Push constants of the shader.
#[repr(C)]
#[derive(Clone, Copy)]
struct Params {
    size: [u32; 2],
    drawn: [u32; 2],
    at: [i32; 2],
    scale: f32,
    anew: u32,
}

/// An image's layout, and the stages and accesses that use it so.
type Held = (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2);

/// How its pictures are read and written: in the general layout, by the compute shader, and how
/// the last is left for the copy after it.
const READ: Held = (vk::ImageLayout::GENERAL, vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_READ);
const WRITTEN: Held = (vk::ImageLayout::GENERAL, vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_WRITE);
const COPIED: Held = (vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_READ);

pub(crate) struct Steady {
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    shader: vk::ShaderModule,
    pipeline: vk::Pipeline,
    /// The pictures made, one after the other in turns, and which was the last; none kept yet.
    pictures: Option<[Image; 2]>,
    last: usize,
    anew: bool,
}

/// What the pass reads of the picture the network was given: the motion vectors and the mask (ready
/// to be read by compute shaders), where the picture drawn starts in them, and its size.
pub(crate) struct Drawn<'a> {
    pub motion: &'a Image,
    pub mask: &'a Image,
    pub at: vk::Offset2D,
    pub size: vk::Extent2D,
}

impl Steady {
    pub(crate) fn new(d: &ash::Device, cache: vk::PipelineCache) -> Result<Steady, String> {
        let mut pass = Steady {
            set_layout: vk::DescriptorSetLayout::null(),
            layout: vk::PipelineLayout::null(),
            shader: vk::ShaderModule::null(),
            pipeline: vk::Pipeline::null(),
            pictures: None,
            last: 0,
            anew: true,
        };
        let made = pass.make(d, cache);
        if made.is_err() {
            pass.destroy_pipeline(d);
        }
        made.map(|()| pass)
    }

    fn make(&mut self, d: &ash::Device, cache: vk::PipelineCache) -> Result<(), String> {
        let compute = vk::ShaderStageFlags::COMPUTE;
        let binding = |n: u32, kind| vk::DescriptorSetLayoutBinding::default().binding(n).descriptor_type(kind).descriptor_count(1).stage_flags(compute);
        let sampled = vk::DescriptorType::SAMPLED_IMAGE;
        let bindings = [binding(0, sampled), binding(1, sampled), binding(2, sampled), binding(3, sampled), binding(4, vk::DescriptorType::STORAGE_IMAGE)];
        let pushed = vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR;
        self.set_layout = unsafe { d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(pushed).bindings(&bindings), None) }
            .map_err(vk_err("create the steadying pass's descriptor set layout"))?;
        let ranges = [vk::PushConstantRange::default().stage_flags(compute).size(size_of::<Params>() as u32)];
        let set_layouts = [self.set_layout];
        self.layout = unsafe { d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts).push_constant_ranges(&ranges), None) }
            .map_err(vk_err("create the steadying pass's pipeline layout"))?;
        let code = ash::util::read_spv(&mut std::io::Cursor::new(SHADER)).map_err(|e| format!("read the steadying pass's shader: {e}"))?;
        self.shader = unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) }.map_err(vk_err("create the steadying pass's shader"))?;
        let stage = vk::PipelineShaderStageCreateInfo::default().stage(compute).module(self.shader).name(c"cs_steady");
        let info = vk::ComputePipelineCreateInfo::default().stage(stage).layout(self.layout);
        self.pipeline =
            unsafe { d.create_compute_pipelines(cache, &[info], None) }.map(|made| made[0]).map_err(|(_, e)| format!("create the steadying pass's pipeline: {e}"))?;
        Ok(())
    }

    /// Makes its pictures for `size`, where they are not that already.
    pub(crate) fn fit(&mut self, gpu: &Gpu, alloc: &mut Allocator, size: vk::Extent2D, garbage: &mut Vec<Image>) -> Result<(), String> {
        if self.pictures.as_ref().is_some_and(|[a, _]| a.extent == size) {
            return Ok(());
        }
        garbage.extend(self.pictures.take().into_iter().flatten());
        let usage = vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC;
        let mut image = || gpu.create_image(alloc, vk::Format::R16G16B16A16_SFLOAT, size, 1, usage, vk::ImageAspectFlags::COLOR);
        let first = image()?;
        match image() {
            Ok(second) => self.pictures = Some([first, second]),
            Err(e) => {
                garbage.push(first);
                return Err(e);
            }
        }
        self.anew = true;
        Ok(())
    }

    /// The network's picture (`network`, in the general layout, ready to be read by compute shaders)
    /// steadied: the image returned has it, ready to be copied from. With `reset` nothing is
    /// kept of the pictures before; `scale` is what the picture is multiplied by to read the signal.
    pub(crate) fn record(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, network: &Image, drawn: &Drawn, scale: f32, reset: bool) -> Option<&Image> {
        let d = &gpu.device;
        let color = vk::ImageAspectFlags::COLOR;
        let pictures = self.pictures.as_ref()?;
        let anew = std::mem::take(&mut self.anew) || reset;
        let (before, next) = (&pictures[self.last], &pictures[1 - self.last]);
        // (What was in the one made now is not kept. The last was left to be copied from; with none
        // yet, it is only bound, and not read.)
        let none = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::NONE);
        barrier(d, cmd, before.image, color, if anew { none } else { COPIED }, READ);
        barrier(d, cmd, next.image, color, none, WRITTEN);
        let read = |image: &Image, layout| [vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: image.view, image_layout: layout }];
        let given = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
        let images = [read(network, READ.0), read(before, READ.0), read(drawn.motion, given), read(drawn.mask, given), read(next, WRITTEN.0)];
        let mut writes = [vk::WriteDescriptorSet::default(); 5];
        for (n, (write, image)) in writes.iter_mut().zip(&images).enumerate() {
            let kind = if n == 4 { vk::DescriptorType::STORAGE_IMAGE } else { vk::DescriptorType::SAMPLED_IMAGE };
            *write = vk::WriteDescriptorSet::default().dst_binding(n as u32).descriptor_type(kind).image_info(image);
        }
        let size = next.extent;
        let params = Params {
            size: [size.width, size.height],
            drawn: [drawn.size.width.max(1), drawn.size.height.max(1)],
            at: [drawn.at.x, drawn.at.y],
            scale: 255.0 * scale,
            anew: u32::from(anew),
        };
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts((&params as *const Params).cast(), size_of::<Params>()) };
        unsafe {
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.pipeline);
            gpu.push_fn.cmd_push_descriptor_set(cmd, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &writes);
            d.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::COMPUTE, 0, bytes);
            d.cmd_dispatch(cmd, size.width.div_ceil(8), size.height.div_ceil(8), 1);
        }
        barrier(d, cmd, next.image, color, WRITTEN, COPIED);
        self.last = 1 - self.last;
        self.pictures.as_ref().map(|pictures| &pictures[self.last])
    }

    /// The pictures before are not the ones before the next: nothing is kept of them at it.
    pub(crate) fn forget(&mut self) {
        self.anew = true;
    }

    fn destroy_pipeline(&self, d: &ash::Device) {
        unsafe {
            d.destroy_pipeline(self.pipeline, None);
            d.destroy_shader_module(self.shader, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
        }
    }

    /// Lets go of it, with the GPU done with it.
    pub(crate) fn destroy(mut self, gpu: &Gpu, alloc: &mut Allocator) {
        for image in self.pictures.take().into_iter().flatten() {
            gpu.destroy_image(alloc, &image);
        }
        self.destroy_pipeline(&gpu.device);
    }
}
