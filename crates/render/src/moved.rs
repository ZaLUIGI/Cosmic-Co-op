//! With an upscaler on: the pass that makes a picture between two upscaled ones, out of the last
//! upscaled one moved to where things are now (see `shaders/moved.wgsl`, and
//! [`crate::upscale::Upscale::plan`] for when).

use crate::gpu::{Gpu, Image, vk_err};
use crate::upscale::Camera;
use ash::vk;

static SHADER: &[u8] = include_bytes!("../shaders/moved.spv");

/// Push constants of the shader.
#[repr(C)]
#[derive(Clone, Copy)]
struct Params {
    shown: [f32; 2],
    drawn: [f32; 2],
    detail: f32,
    near: f32,
    far: f32,
    relit: f32,
}

/// What the pass reads: this picture as it was drawn (`drawn` of it, from the images' corner),
/// its depth, motion vectors and mask, and the last upscaled picture.
pub(crate) struct Inputs<'a> {
    pub picture: &'a Image,
    pub depth: &'a Image,
    pub motion: &'a Image,
    /// How little to trust the pictures before (see `motion_out` in the uber shader).
    pub mask: &'a Image,
    pub last: &'a Image,
    /// The depth of the last upscaled picture, as it was drawn.
    pub last_depth: &'a Image,
    /// And its colour, as it was drawn.
    pub last_picture: &'a Image,
    /// And its mask.
    pub last_mask: &'a Image,
    pub drawn: vk::Extent2D,
    /// The colour channels hold the signal times this.
    pub signal: f32,
    /// What the depths are of.
    pub camera: Camera,
    /// The picture drawn is in another light than the upscaled one: the game's own, where the
    /// upscaled pictures are of light traced that DLSS Ray Reconstruction makes the picture of
    /// (drawn between two of those, a surface has no traced light to be shown in).
    pub relit: bool,
}

pub(crate) struct MovedPass {
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    shader: vk::ShaderModule,
    sampler: vk::Sampler,
    pipeline: vk::Pipeline,
    /// The format it draws.
    pub format: vk::Format,
}

impl MovedPass {
    pub(crate) fn new(d: &ash::Device, cache: vk::PipelineCache, format: vk::Format) -> Result<MovedPass, String> {
        let mut pass = MovedPass {
            set_layout: vk::DescriptorSetLayout::null(),
            layout: vk::PipelineLayout::null(),
            shader: vk::ShaderModule::null(),
            sampler: vk::Sampler::null(),
            pipeline: vk::Pipeline::null(),
            format,
        };
        let made = pass.make(d, cache);
        if made.is_err() {
            pass.destroy(d);
        }
        made.map(|()| pass)
    }

    fn make(&mut self, d: &ash::Device, cache: vk::PipelineCache) -> Result<(), String> {
        let fragment = vk::ShaderStageFlags::FRAGMENT;
        let binding = |n: u32, kind| vk::DescriptorSetLayoutBinding::default().binding(n).descriptor_type(kind).descriptor_count(1).stage_flags(fragment);
        let bindings = [0, 1, 2, 3, 4, 5, 6, 7, 8].map(|n| binding(n, if n == 4 { vk::DescriptorType::SAMPLER } else { vk::DescriptorType::SAMPLED_IMAGE }));
        let pushed = vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR;
        self.set_layout = unsafe { d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(pushed).bindings(&bindings), None) }
            .map_err(vk_err("create the moved picture's descriptor set layout"))?;
        let ranges = [vk::PushConstantRange::default().stage_flags(fragment).size(size_of::<Params>() as u32)];
        let set_layouts = [self.set_layout];
        self.layout = unsafe { d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts).push_constant_ranges(&ranges), None) }
            .map_err(vk_err("create the moved picture's pipeline layout"))?;
        let code = ash::util::read_spv(&mut std::io::Cursor::new(SHADER)).map_err(|e| format!("read the moved picture's shader: {e}"))?;
        self.shader = unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) }.map_err(vk_err("create the moved picture's shader"))?;
        let clamp = vk::SamplerAddressMode::CLAMP_TO_EDGE;
        let sampler = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .address_mode_u(clamp)
            .address_mode_v(clamp)
            .address_mode_w(clamp);
        self.sampler = unsafe { d.create_sampler(&sampler, None) }.map_err(vk_err("create the moved picture's sampler"))?;
        let stages = [
            vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(self.shader).name(c"vs_moved"),
            vk::PipelineShaderStageCreateInfo::default().stage(fragment).module(self.shader).name(c"fs_moved"),
        ];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default().polygon_mode(vk::PolygonMode::FILL).line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let attachments = [vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let formats = [self.format];
        let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&multisample)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(self.layout)
            .push_next(&mut rendering);
        self.pipeline =
            unsafe { d.create_graphics_pipelines(cache, &[info], None) }.map_err(|(_, e)| format!("create the moved picture's pipeline: {e}"))?[0];
        Ok(())
    }

    /// Records the pass: the inputs ready to be read by fragment shaders, `target` a colour
    /// attachment, of the shown picture's size.
    pub(crate) fn record(&self, gpu: &Gpu, cmd: vk::CommandBuffer, inputs: &Inputs, target: &Image) {
        let d = &gpu.device;
        let whole = vk::Rect2D { offset: vk::Offset2D::default(), extent: target.extent };
        let color = [vk::RenderingAttachmentInfo::default()
            .image_view(target.view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::DONT_CARE)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let info = vk::RenderingInfo::default().render_area(whole).layer_count(1).color_attachments(&color);
        let read = |image: &Image| [vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: image.view, image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL }];
        let images = [inputs.picture, inputs.depth, inputs.motion, inputs.last, inputs.mask, inputs.last_depth, inputs.last_picture, inputs.last_mask].map(read);
        let sampler = [vk::DescriptorImageInfo { sampler: self.sampler, image_view: vk::ImageView::null(), image_layout: vk::ImageLayout::UNDEFINED }];
        let image = |binding: u32, n: usize| vk::WriteDescriptorSet::default().dst_binding(binding).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&images[n]);
        let writes = [
            image(0, 0),
            image(1, 1),
            image(2, 2),
            image(3, 3),
            vk::WriteDescriptorSet::default().dst_binding(4).descriptor_type(vk::DescriptorType::SAMPLER).image_info(&sampler),
            image(5, 4),
            image(6, 5),
            image(7, 6),
            image(8, 7),
        ];
        let size = |e: vk::Extent2D| [e.width as f32, e.height as f32];
        let params = Params { shown: size(target.extent), drawn: size(inputs.drawn), detail: DETAIL * inputs.signal, near: inputs.camera.near, far: inputs.camera.far, relit: if inputs.relit { 1.0 } else { 0.0 } };
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts((&params as *const Params).cast(), size_of::<Params>()) };
        unsafe {
            d.cmd_begin_rendering(cmd, &info);
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            let [w, h] = size(target.extent);
            d.cmd_set_viewport(cmd, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: w, height: h, min_depth: 0.0, max_depth: 1.0 }]);
            d.cmd_set_scissor(cmd, 0, &[whole]);
            gpu.push_fn.cmd_push_descriptor_set(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &writes);
            d.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::FRAGMENT, 0, bytes);
            d.cmd_draw(cmd, 3, 1, 0, 0);
            d.cmd_end_rendering(cmd);
        }
    }

    /// Lets go of it, with the GPU done with it.
    pub(crate) fn destroy(&self, d: &ash::Device) {
        unsafe {
            d.destroy_pipeline(self.pipeline, None);
            d.destroy_sampler(self.sampler, None);
            d.destroy_shader_module(self.shader, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
        }
    }
}

/// How far past the colours drawn round a pixel the last picture's may lie at the least (white is
/// 1), so that fine detail the upscaler found is not taken for something that changed.
const DETAIL: f32 = 0.06;
