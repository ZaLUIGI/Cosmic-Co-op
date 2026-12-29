//! With DLSS Ray Reconstruction: the albedo guide where the path tracer hit nothing made the colour
//! drawn there, as the kit is given the picture (see `shaders/sky_albedo.wgsl`).

use crate::gpu::{Gpu, Image, vk_err};
use crate::upscale::Guide;
use ash::vk;

static SHADER: &[u8] = include_bytes!("../shaders/sky_albedo.spv");

/// Push constants of the shader.
#[repr(C)]
#[derive(Clone, Copy)]
struct Params {
    at: [i32; 2],
    color_at: [i32; 2],
    size: [u32; 2],
    scale: f32,
    unused: f32,
}

pub(crate) struct SkyAlbedoPass {
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    shader: vk::ShaderModule,
    pipeline: vk::Pipeline,
}

impl SkyAlbedoPass {
    pub(crate) fn new(d: &ash::Device, cache: vk::PipelineCache) -> Result<SkyAlbedoPass, String> {
        let mut pass = SkyAlbedoPass {
            set_layout: vk::DescriptorSetLayout::null(),
            layout: vk::PipelineLayout::null(),
            shader: vk::ShaderModule::null(),
            pipeline: vk::Pipeline::null(),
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
        let bindings = [
            binding(0, vk::DescriptorType::SAMPLED_IMAGE),
            binding(1, vk::DescriptorType::SAMPLED_IMAGE),
            binding(2, vk::DescriptorType::STORAGE_IMAGE),
        ];
        let pushed = vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR;
        self.set_layout = unsafe { d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(pushed).bindings(&bindings), None) }
            .map_err(vk_err("create the sky albedo's descriptor set layout"))?;
        let ranges = [vk::PushConstantRange::default().stage_flags(compute).size(size_of::<Params>() as u32)];
        let set_layouts = [self.set_layout];
        self.layout = unsafe { d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts).push_constant_ranges(&ranges), None) }
            .map_err(vk_err("create the sky albedo's pipeline layout"))?;
        let code = ash::util::read_spv(&mut std::io::Cursor::new(SHADER)).map_err(|e| format!("read the sky albedo's shader: {e}"))?;
        self.shader = unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) }.map_err(vk_err("create the sky albedo's shader"))?;
        let stage = vk::PipelineShaderStageCreateInfo::default().stage(compute).module(self.shader).name(c"cs_sky_albedo");
        let info = vk::ComputePipelineCreateInfo::default().stage(stage).layout(self.layout);
        self.pipeline =
            unsafe { d.create_compute_pipelines(cache, &[info], None) }.map_err(|(_, e)| format!("create the sky albedo's pipeline: {e}"))?[0];
        Ok(())
    }

    /// Records the pass over `size` from `at` in the guides (`color_at` in `color`, which is ready
    /// to be read by compute shaders; the guides are in `GENERAL`, the tracer's writes to them
    /// done): `albedo` written where `specular_albedo` says the tracer hit nothing, and ready to be
    /// read after it. `scale`: what the colour is multiplied by to read the signal.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(&self, gpu: &Gpu, cmd: vk::CommandBuffer, color: &Image, color_at: vk::Offset2D, albedo: &Guide, specular_albedo: &Guide, at: vk::Offset2D, size: vk::Extent2D, scale: f32) {
        let d = &gpu.device;
        let shader_rw = vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE;
        // (What the tracer, and the frames before, did with the guides, done first.)
        let before = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(vk::AccessFlags2::MEMORY_WRITE | vk::AccessFlags2::MEMORY_READ)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(shader_rw);
        let after = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
        let read = [vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: color.view, image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL }];
        let marks = [vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: specular_albedo.view, image_layout: vk::ImageLayout::GENERAL }];
        let write = [vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: albedo.view, image_layout: vk::ImageLayout::GENERAL }];
        let writes = [
            vk::WriteDescriptorSet::default().dst_binding(0).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&read),
            vk::WriteDescriptorSet::default().dst_binding(1).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&marks),
            vk::WriteDescriptorSet::default().dst_binding(2).descriptor_type(vk::DescriptorType::STORAGE_IMAGE).image_info(&write),
        ];
        let params = Params { at: [at.x, at.y], color_at: [color_at.x, color_at.y], size: [size.width, size.height], scale, unused: 0.0 };
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts((&params as *const Params).cast(), size_of::<Params>()) };
        unsafe {
            d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[before]));
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.pipeline);
            gpu.push_fn.cmd_push_descriptor_set(cmd, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &writes);
            d.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::COMPUTE, 0, bytes);
            d.cmd_dispatch(cmd, size.width.div_ceil(8), size.height.div_ceil(8), 1);
            d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[after]));
        }
    }

    /// Lets go of it, with the GPU done with it.
    pub(crate) fn destroy(&self, d: &ash::Device) {
        unsafe {
            d.destroy_pipeline(self.pipeline, None);
            d.destroy_shader_module(self.shader, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
        }
    }
}
