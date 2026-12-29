//! With AMD FSR 4 on an HDR picture: the passes that make the picture linear light for the
//! network and bring its picture back (see `shaders/linear.wgsl`).

use crate::gpu::{Gpu, Image, vk_err};
use ash::vk;

static SHADER: &[u8] = include_bytes!("../shaders/linear.spv");

/// Push constants of the shader.
#[repr(C)]
#[derive(Clone, Copy)]
struct Params {
    at: [i32; 2],
    size: [u32; 2],
    gamma: f32,
    headroom: f32,
}

pub(crate) struct LinearPass {
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    shader: vk::ShaderModule,
    to_linear: vk::Pipeline,
    from_linear: vk::Pipeline,
}

impl LinearPass {
    pub(crate) fn new(d: &ash::Device, cache: vk::PipelineCache) -> Result<LinearPass, String> {
        let mut pass = LinearPass {
            set_layout: vk::DescriptorSetLayout::null(),
            layout: vk::PipelineLayout::null(),
            shader: vk::ShaderModule::null(),
            to_linear: vk::Pipeline::null(),
            from_linear: vk::Pipeline::null(),
        };
        let made = pass.make(d, cache);
        if made.is_err() {
            pass.destroy(d);
        }
        made.map(|()| pass)
    }

    fn make(&mut self, d: &ash::Device, cache: vk::PipelineCache) -> Result<(), String> {
        let compute = vk::ShaderStageFlags::COMPUTE;
        let binding = |n: u32, kind| vk::DescriptorSetLayoutBinding::default().binding(n).descriptor_type(kind).descriptor_count(1).stage_flags(compute);
        let bindings = [binding(0, vk::DescriptorType::SAMPLED_IMAGE), binding(1, vk::DescriptorType::STORAGE_IMAGE)];
        let pushed = vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR;
        self.set_layout = unsafe { d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(pushed).bindings(&bindings), None) }
            .map_err(vk_err("create the linear light pass's descriptor set layout"))?;
        let ranges = [vk::PushConstantRange::default().stage_flags(compute).size(size_of::<Params>() as u32)];
        let set_layouts = [self.set_layout];
        self.layout = unsafe { d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts).push_constant_ranges(&ranges), None) }
            .map_err(vk_err("create the linear light pass's pipeline layout"))?;
        let code = ash::util::read_spv(&mut std::io::Cursor::new(SHADER)).map_err(|e| format!("read the linear light pass's shader: {e}"))?;
        self.shader = unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) }.map_err(vk_err("create the linear light pass's shader"))?;
        let pipeline = |entry: &'static std::ffi::CStr| {
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(compute).module(self.shader).name(entry);
            let info = vk::ComputePipelineCreateInfo::default().stage(stage).layout(self.layout);
            unsafe { d.create_compute_pipelines(cache, &[info], None) }.map(|made| made[0]).map_err(|(_, e)| format!("create the linear light pass's pipeline: {e}"))
        };
        self.to_linear = pipeline(c"cs_to_linear")?;
        self.from_linear = pipeline(c"cs_from_linear")?;
        Ok(())
    }

    /// Records one of the passes over `size` pixels: `source` (in `source_layout`, ready for
    /// compute shaders to read, from `at`) into `dest`, which is in `GENERAL` and is ready to be
    /// read by compute shaders after it. With `source` and `dest` the same image, in place.
    fn record(&self, gpu: &Gpu, cmd: vk::CommandBuffer, pipeline: vk::Pipeline, source: &Image, source_layout: vk::ImageLayout, at: vk::Offset2D, dest: &Image, size: vk::Extent2D) {
        let d = &gpu.device;
        let shader_rw = vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE;
        let sync = |memory: vk::MemoryBarrier2| unsafe { d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[memory])) };
        // (What wrote the images before is done first, and the pass's writes are done before what
        // follows reads them.)
        let before = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(shader_rw)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(shader_rw);
        let read = [vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: source.view, image_layout: source_layout }];
        let write = [vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: dest.view, image_layout: vk::ImageLayout::GENERAL }];
        let writes = [
            vk::WriteDescriptorSet::default().dst_binding(0).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&read),
            vk::WriteDescriptorSet::default().dst_binding(1).descriptor_type(vk::DescriptorType::STORAGE_IMAGE).image_info(&write),
        ];
        let params = Params { at: [at.x, at.y], size: [size.width, size.height], gamma: crate::hdr::GAMMA, headroom: crate::hdr::HEADROOM };
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts((&params as *const Params).cast(), size_of::<Params>()) };
        sync(before);
        unsafe {
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline);
            gpu.push_fn.cmd_push_descriptor_set(cmd, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &writes);
            d.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::COMPUTE, 0, bytes);
            d.cmd_dispatch(cmd, size.width.div_ceil(8), size.height.div_ceil(8), 1);
        }
        sync(before);
    }

    /// The signal divided by eight in `source` (ready to be read by compute shaders) made linear
    /// light in `linear`, which is in `GENERAL`.
    pub(crate) fn encode(&self, gpu: &Gpu, cmd: vk::CommandBuffer, source: &Image, at: vk::Offset2D, linear: &Image, size: vk::Extent2D) {
        self.record(gpu, cmd, self.to_linear, source, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, at, linear, size);
    }

    /// The kit's linear light picture, in `GENERAL`, made the signal divided by eight where it is.
    pub(crate) fn decode(&self, gpu: &Gpu, cmd: vk::CommandBuffer, picture: &Image, size: vk::Extent2D) {
        self.record(gpu, cmd, self.from_linear, picture, vk::ImageLayout::GENERAL, vk::Offset2D::default(), picture, size);
    }

    /// Lets go of it, with the GPU done with it.
    pub(crate) fn destroy(&self, d: &ash::Device) {
        unsafe {
            d.destroy_pipeline(self.to_linear, None);
            d.destroy_pipeline(self.from_linear, None);
            d.destroy_shader_module(self.shader, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
        }
    }
}
