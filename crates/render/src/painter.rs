//! Paints egui's triangles with Vulkan, as the launcher's renderer (egui-wgpu 0.29 through
//! eframe) paints them in its window, so a page of the launcher drawn here looks the same: the
//! same textures (sRGB, so filtering happens in linear light), the same shader (see
//! `shaders/egui.wgsl`), premultiplied blending and a scissor for each clip rectangle.
//!
//! One layout, in egui points, is drawn on any canvas at a scale and an offset (see
//! [`placement`]): the game's settings menu is laid out once and drawn on the window and on the
//! headset's screen.

use crate::gpu::{Allocator, Gpu, HostBuffer, Image, Result, barrier};
use crate::overlay::{Canvas, attachment};
use ash::vk;
use egui::epaint::{ImageData, Primitive, Vertex};
use egui::{ClippedPrimitive, TextureFilter, TextureId, TextureOptions, TextureWrapMode, TexturesDelta};
use std::collections::HashMap;
use std::sync::Arc;

/// Compiled from `shaders/egui.wgsl` by `cargo run -p sb4-shaders`.
static SHADER: &[u8] = include_bytes!("../shaders/egui.spv");

/// The texture format egui's pictures are kept in: their bytes are sRGB, premultiplied.
const TEXTURE_FORMAT: vk::Format = vk::Format::R8G8B8A8_SRGB;

/// Pages drawn into one frame slot's buffers at most (the window and the headset's screen).
const DRAWS_PER_SLOT: usize = 2;

/// A page to show: egui's triangles, and the size of the layout they are in, in points.
#[derive(Clone)]
pub struct Page {
    pub primitives: Arc<Vec<ClippedPrimitive>>,
    pub size: [f32; 2],
    /// It covers the whole window, not only the game's picture in it: a touch screen's controls,
    /// which may be beside the picture.
    pub whole: bool,
    /// HDR calibration: test patches on the page, their rectangles in the layout's points.
    pub patches: Vec<Patch>,
}

/// A test patch of the HDR calibration: inside `rect` (left, top, right, bottom) the page's
/// own brightness there, from black to white, picks a level between the two `levels`, which
/// are nits, or with `signal` values of the game's signal (1 = white) shown as the picture is.
/// With `compare` the picture inside `rect` is shown as without HDR instead (see
/// `sb4_look::settings::HdrPatch`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    pub rect: [f32; 4],
    pub levels: [f32; 2],
    pub signal: bool,
    pub compare: bool,
}

/// What the renderer is given after each egui frame: the page to show (`None` to show none),
/// and the pictures egui made, changed or let go of, which are taken whether or not a page is
/// shown.
#[derive(Clone, Default)]
pub struct MenuFrame {
    pub page: Option<Page>,
    pub textures: TexturesDelta,
}

/// Where a layout `size` points across goes on a picture (left, top, right, bottom, in
/// pixels): as large as fits, in the middle. Returns its top left corner in pixels and the
/// pixels per point.
pub fn placement(picture: [f32; 4], size: [f32; 2]) -> ([f32; 2], f32) {
    let (w, h) = (picture[2] - picture[0], picture[3] - picture[1]);
    let scale = (w / size[0].max(1.0)).min(h / size[1].max(1.0)).max(0.0);
    let origin = [picture[0] + (w - size[0] * scale) / 2.0, picture[1] + (h - size[1] * scale) / 2.0];
    (origin, scale)
}

/// The scissor for a clip rectangle in points, placed at `origin` and `scale`, on a canvas
/// `extent` pixels big: whole pixels, inside the canvas. `None` when nothing of it is left.
fn scissor(clip: egui::Rect, origin: [f32; 2], scale: f32, extent: vk::Extent2D) -> Option<vk::Rect2D> {
    let (w, h) = (extent.width as f32, extent.height as f32);
    let x0 = (origin[0] + clip.min.x * scale).round().clamp(0.0, w);
    let y0 = (origin[1] + clip.min.y * scale).round().clamp(0.0, h);
    let x1 = (origin[0] + clip.max.x * scale).round().clamp(x0, w);
    let y1 = (origin[1] + clip.max.y * scale).round().clamp(y0, h);
    (x1 > x0 && y1 > y0).then(|| vk::Rect2D {
        offset: vk::Offset2D { x: x0 as i32, y: y0 as i32 },
        extent: vk::Extent2D { width: (x1 - x0) as u32, height: (y1 - y0) as u32 },
    })
}

/// A picture's RGBA bytes as egui-wgpu uploads them: colour pictures as they are, the font
/// atlas's coverage as premultiplied white.
fn bytes_of(image: &ImageData) -> Vec<u8> {
    match image {
        ImageData::Color(image) => image.pixels.iter().flat_map(|c| c.to_array()).collect(),
        ImageData::Font(image) => image.srgba_pixels(None).flat_map(|c| c.to_array()).collect(),
    }
}

struct Texture {
    image: Image,
    options: TextureOptions,
}

/// One mesh to draw: its picture, its clip rectangle, and where its triangles are.
struct Mesh {
    texture: TextureId,
    clip: egui::Rect,
    first_index: u32,
    indices: u32,
    vertex_offset: i32,
}

pub(crate) struct Painter {
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    shader: vk::ShaderModule,
    /// One for each format drawn on (the window's and the headset's screen's).
    pipelines: Vec<(vk::Format, vk::Pipeline)>,
    samplers: Vec<(TextureOptions, vk::Sampler)>,
    textures: HashMap<TextureId, Texture>,
    /// What egui changed, not yet in the GPU.
    pending: Vec<TexturesDelta>,
    /// Pictures let go of, each with how many more frame slots must be waited for before it
    /// can be freed (frames still being drawn may use it).
    garbage: Vec<(usize, Image)>,
    /// Each frame slot's triangles, and how much of them that slot's drawing has used.
    vertices: Vec<HostBuffer>,
    indices: Vec<HostBuffer>,
    used: Vec<(usize, usize)>,
    /// Whether a page did not fit its buffers (said once).
    overflowed: bool,
}

impl Painter {
    pub fn new(gpu: &Gpu) -> Result<Painter> {
        let d = &gpu.device;
        let binding = |n: u32, kind: vk::DescriptorType| {
            vk::DescriptorSetLayoutBinding::default().binding(n).descriptor_type(kind).descriptor_count(1).stage_flags(vk::ShaderStageFlags::FRAGMENT)
        };
        let bindings = [binding(0, vk::DescriptorType::SAMPLED_IMAGE), binding(1, vk::DescriptorType::SAMPLER)];
        let set_layout = unsafe {
            d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR).bindings(&bindings),
                None,
            )
        }
        .map_err(|e| format!("create the page painter's descriptor set layout: {e}"))?;
        // The canvas's size, the layout's corner on it, and the pixels per point.
        let ranges = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::VERTEX).size(24)];
        let set_layouts = [set_layout];
        let layout = match unsafe { d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts).push_constant_ranges(&ranges), None) } {
            Ok(layout) => layout,
            Err(e) => {
                unsafe { d.destroy_descriptor_set_layout(set_layout, None) };
                return Err(format!("create the page painter's pipeline layout: {e}").into());
            }
        };
        let shader = ash::util::read_spv(&mut std::io::Cursor::new(SHADER))
            .map_err(|e| format!("read the page painter's shader: {e}"))
            .and_then(|code| {
                unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) }
                    .map_err(|e| format!("create the page painter's shader module: {e}"))
            });
        let shader = match shader {
            Ok(shader) => shader,
            Err(e) => {
                unsafe {
                    d.destroy_pipeline_layout(layout, None);
                    d.destroy_descriptor_set_layout(set_layout, None);
                }
                return Err(e.into());
            }
        };
        let slots = crate::renderer::FRAMES_IN_FLIGHT;
        Ok(Painter {
            set_layout,
            layout,
            shader,
            pipelines: Vec::new(),
            samplers: Vec::new(),
            textures: HashMap::new(),
            pending: Vec::new(),
            garbage: Vec::new(),
            vertices: (0..slots).map(|_| HostBuffer::null()).collect(),
            indices: (0..slots).map(|_| HostBuffer::null()).collect(),
            used: vec![(0, 0); slots],
            overflowed: false,
        })
    }

    /// Takes egui's changes to its pictures, to be made before the next drawing.
    pub fn queue(&mut self, delta: TexturesDelta) {
        if !delta.set.is_empty() || !delta.free.is_empty() {
            self.pending.push(delta);
        }
    }

    /// Puts what egui changed into the GPU, through the `setup` command buffer (and waits for
    /// it). Pictures let go of are freed once no frame can be using them.
    pub fn upload(&mut self, gpu: &Gpu, alloc: &mut Allocator, setup: vk::CommandBuffer) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        // The bytes' total, so that each picture goes straight into the staging buffer.
        let mut size = 0u64;
        // The image, whether it is new, and the part written; and the picture written there.
        let mut copies: Vec<(vk::Image, bool, vk::BufferImageCopy)> = Vec::new();
        let mut pictures: Vec<ImageData> = Vec::new();
        for delta in std::mem::take(&mut self.pending) {
            for (id, change) in delta.set {
                let [w, h] = change.image.size();
                if w == 0 || h == 0 {
                    continue;
                }
                let (image, fresh, [x, y]) = match change.pos {
                    None => {
                        let extent = vk::Extent2D { width: w as u32, height: h as u32 };
                        let image = gpu.create_image(
                            alloc,
                            TEXTURE_FORMAT,
                            extent,
                            1,
                            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
                            vk::ImageAspectFlags::COLOR,
                        )?;
                        let handle = image.image;
                        if let Some(old) = self.textures.insert(id, Texture { image, options: change.options }) {
                            self.garbage.push((crate::renderer::FRAMES_IN_FLIGHT, old.image));
                        }
                        (handle, true, [0, 0])
                    }
                    Some(pos) => match self.textures.get(&id) {
                        Some(texture) => (texture.image.image, false, pos),
                        None => continue,
                    },
                };
                let offset = size;
                size += (w * h * 4) as u64;
                let region = vk::BufferImageCopy::default()
                    .buffer_offset(offset)
                    .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1))
                    .image_offset(vk::Offset3D { x: x as i32, y: y as i32, z: 0 })
                    .image_extent(vk::Extent3D { width: w as u32, height: h as u32, depth: 1 });
                copies.push((image, fresh, region));
                pictures.push(change.image);
            }
            for id in delta.free {
                if let Some(texture) = self.textures.remove(&id) {
                    self.garbage.push((crate::renderer::FRAMES_IN_FLIGHT, texture.image));
                }
            }
        }
        if copies.is_empty() {
            return Ok(());
        }
        let mut staging = gpu.create_host_buffer(size, vk::BufferUsageFlags::TRANSFER_SRC)?;
        for ((_, _, region), picture) in copies.iter().zip(&pictures) {
            let at = region.buffer_offset as usize;
            match picture {
                // Its pixels are its RGBA bytes, in order.
                ImageData::Color(image) => staging.write(at, bytemuck::cast_slice(&image.pixels)),
                ImageData::Font(_) => staging.write(at, &bytes_of(picture)),
            }
        }
        let d = &gpu.device;
        let upload = crate::renderer::Renderer::one_off(gpu, setup, |cmd| {
            let none = (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::NONE, vk::AccessFlags2::NONE);
            let read = (vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::PipelineStageFlags2::FRAGMENT_SHADER, vk::AccessFlags2::SHADER_SAMPLED_READ);
            let dst = (vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::PipelineStageFlags2::COPY, vk::AccessFlags2::TRANSFER_WRITE);
            for (image, fresh, region) in &copies {
                barrier(d, cmd, *image, vk::ImageAspectFlags::COLOR, if *fresh { none } else { read }, dst);
                // SAFETY: recording into `cmd`; the staging buffer and the image are live.
                unsafe { d.cmd_copy_buffer_to_image(cmd, staging.buffer, *image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, std::slice::from_ref(region)) };
                barrier(d, cmd, *image, vk::ImageAspectFlags::COLOR, dst, read);
            }
        });
        gpu.destroy_host_buffer(&mut staging);
        upload
    }

    /// Frame slot `slot` is free again (its fence waited for): its buffers can be written and
    /// grown, and pictures let go of long enough ago are freed. `page` is the page shown now.
    pub fn slot_ready(&mut self, gpu: &Gpu, alloc: &mut Allocator, slot: usize, page: Option<&Page>) -> Result<()> {
        let mut kept = Vec::new();
        for (wait, image) in std::mem::take(&mut self.garbage) {
            if wait <= 1 {
                gpu.destroy_image(alloc, &image);
            } else {
                kept.push((wait - 1, image));
            }
        }
        self.garbage = kept;
        let slot = slot % self.used.len();
        self.used[slot] = (0, 0);
        if let Some(page) = page {
            let (mut vertices, mut indices) = (0, 0);
            for primitive in page.primitives.iter() {
                if let Primitive::Mesh(mesh) = &primitive.primitive {
                    vertices += std::mem::size_of_val(mesh.vertices.as_slice());
                    indices += std::mem::size_of_val(mesh.indices.as_slice());
                }
            }
            gpu.ensure_host_buffer(&mut self.vertices[slot], (vertices * DRAWS_PER_SLOT) as u64, vk::BufferUsageFlags::VERTEX_BUFFER)?;
            gpu.ensure_host_buffer(&mut self.indices[slot], (indices * DRAWS_PER_SLOT) as u64, vk::BufferUsageFlags::INDEX_BUFFER)?;
        }
        Ok(())
    }

    fn pipeline(&mut self, gpu: &Gpu, format: vk::Format) -> Result<vk::Pipeline> {
        if let Some(&(_, pipeline)) = self.pipelines.iter().find(|(f, _)| *f == format) {
            return Ok(pipeline);
        }
        let d = &gpu.device;
        let stages = [
            vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(self.shader).name(c"vs_egui"),
            vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::FRAGMENT).module(self.shader).name(c"fs_egui"),
        ];
        let bindings = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(std::mem::size_of::<Vertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attribute = |location: u32, format: vk::Format, offset: u32| {
            vk::VertexInputAttributeDescription::default().location(location).binding(0).format(format).offset(offset)
        };
        // egui's vertex: position and texture position in points, then the colour as bytes.
        let attributes = [
            attribute(0, vk::Format::R32G32_SFLOAT, 0),
            attribute(1, vk::Format::R32G32_SFLOAT, 8),
            attribute(2, vk::Format::R8G8B8A8_UNORM, 16),
        ];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default().vertex_binding_descriptions(&bindings).vertex_attribute_descriptions(&attributes);
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default().polygon_mode(vk::PolygonMode::FILL).cull_mode(vk::CullModeFlags::NONE).line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
        // Premultiplied alpha, as egui-wgpu blends.
        let attachments = [vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::ONE)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_DST_ALPHA)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let formats = [format];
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
        let pipeline = unsafe { d.create_graphics_pipelines(vk::PipelineCache::null(), &[info], None) }
            .map_err(|(_, e)| format!("create the page painter's pipeline: {e}"))?[0];
        self.pipelines.push((format, pipeline));
        Ok(pipeline)
    }

    /// The sampler for pictures drawn with `options`.
    fn sampler(&mut self, gpu: &Gpu, options: TextureOptions) -> Result<vk::Sampler> {
        if let Some(&(_, sampler)) = self.samplers.iter().find(|(o, _)| *o == options) {
            return Ok(sampler);
        }
        let filter = |f: TextureFilter| match f {
            TextureFilter::Nearest => vk::Filter::NEAREST,
            TextureFilter::Linear => vk::Filter::LINEAR,
        };
        let wrap = match options.wrap_mode {
            TextureWrapMode::ClampToEdge => vk::SamplerAddressMode::CLAMP_TO_EDGE,
            TextureWrapMode::Repeat => vk::SamplerAddressMode::REPEAT,
            TextureWrapMode::MirroredRepeat => vk::SamplerAddressMode::MIRRORED_REPEAT,
        };
        let sampler = unsafe {
            gpu.device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(filter(options.magnification))
                    .min_filter(filter(options.minification))
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(wrap)
                    .address_mode_v(wrap)
                    .address_mode_w(wrap)
                    .max_lod(0.0),
                None,
            )
        }
        .map_err(|e| format!("create a page sampler: {e}"))?;
        self.samplers.push((options, sampler));
        Ok(sampler)
    }

    /// Draws `page` over the picture at `picture` (left, top, right, bottom, in pixels) on
    /// `canvas`, which is left a colour attachment. Returns the pixels per point it drew at.
    pub fn draw(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, slot: usize, canvas: &Canvas, picture: [f32; 4], page: &Page) -> Result<f32> {
        let (origin, scale) = placement(picture, page.size);
        let pipeline = self.pipeline(gpu, canvas.format)?;
        let slot = slot % self.used.len();
        let (mut vertex_at, mut index_at) = self.used[slot];
        let mut meshes = Vec::new();
        for primitive in page.primitives.iter() {
            let Primitive::Mesh(mesh) = &primitive.primitive else { continue };
            if mesh.indices.is_empty() {
                continue;
            }
            let vertices: &[u8] = bytemuck::cast_slice(&mesh.vertices);
            let indices: &[u8] = bytemuck::cast_slice(&mesh.indices);
            if vertex_at + vertices.len() > self.vertices[slot].size as usize || index_at + indices.len() > self.indices[slot].size as usize {
                if !self.overflowed {
                    eprintln!("[render] the settings menu did not fit its buffers this frame; part of it is not drawn");
                    self.overflowed = true;
                }
                break;
            }
            self.vertices[slot].write(vertex_at, vertices);
            self.indices[slot].write(index_at, indices);
            meshes.push(Mesh {
                texture: mesh.texture_id,
                clip: primitive.clip_rect,
                first_index: (index_at / 4) as u32,
                indices: mesh.indices.len() as u32,
                vertex_offset: (vertex_at / std::mem::size_of::<Vertex>()) as i32,
            });
            vertex_at += vertices.len();
            index_at += indices.len();
        }
        self.used[slot] = (vertex_at, index_at);
        let d = &gpu.device;
        if let Some(before) = canvas.before {
            barrier(d, cmd, canvas.image, vk::ImageAspectFlags::COLOR, before, attachment());
        }
        if meshes.is_empty() {
            return Ok(scale);
        }
        let mut bound = Vec::with_capacity(meshes.len());
        for mesh in &meshes {
            let Some(texture) = self.textures.get(&mesh.texture) else { continue };
            let (view, options) = (texture.image.view, texture.options);
            let Some(scissor) = scissor(mesh.clip, origin, scale, canvas.extent) else { continue };
            bound.push((view, self.sampler(gpu, options)?, scissor, mesh));
        }
        let color = [vk::RenderingAttachmentInfo::default()
            .image_view(canvas.view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: canvas.extent };
        let info = vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&color);
        let view = [canvas.extent.width as f32, canvas.extent.height as f32, origin[0], origin[1], scale, 0.0];
        // SAFETY: recording into `cmd`, which is in the recording state; every handle is live,
        // and the triangles were written inside the buffers.
        unsafe {
            d.cmd_begin_rendering(cmd, &info);
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
            d.cmd_set_viewport(cmd, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: view[0], height: view[1], min_depth: 0.0, max_depth: 1.0 }]);
            d.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::VERTEX, 0, bytemuck::cast_slice(&view));
            d.cmd_bind_vertex_buffers(cmd, 0, &[self.vertices[slot].buffer], &[0]);
            d.cmd_bind_index_buffer(cmd, self.indices[slot].buffer, 0, vk::IndexType::UINT32);
            for (image_view, sampler, scissor, mesh) in bound {
                let image_info = [vk::DescriptorImageInfo::default().image_view(image_view).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
                let sampler_info = [vk::DescriptorImageInfo::default().sampler(sampler)];
                let writes = [
                    vk::WriteDescriptorSet::default().dst_binding(0).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&image_info),
                    vk::WriteDescriptorSet::default().dst_binding(1).descriptor_type(vk::DescriptorType::SAMPLER).image_info(&sampler_info),
                ];
                gpu.push_fn.cmd_push_descriptor_set(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &writes);
                d.cmd_set_scissor(cmd, 0, &[scissor]);
                d.cmd_draw_indexed(cmd, mesh.indices, 1, mesh.first_index, mesh.vertex_offset, 0);
            }
            d.cmd_end_rendering(cmd);
        }
        Ok(scale)
    }

    /// Frees what the GPU holds. The GPU must be idle.
    pub fn destroy(mut self, gpu: &Gpu, alloc: &mut Allocator) {
        let d = &gpu.device;
        unsafe {
            for (_, pipeline) in self.pipelines.drain(..) {
                d.destroy_pipeline(pipeline, None);
            }
            for (_, sampler) in self.samplers.drain(..) {
                d.destroy_sampler(sampler, None);
            }
            d.destroy_shader_module(self.shader, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
        }
        for (_, texture) in self.textures.drain() {
            gpu.destroy_image(alloc, &texture.image);
        }
        for (_, image) in self.garbage.drain(..) {
            gpu.destroy_image(alloc, &image);
        }
        for buffer in self.vertices.iter_mut().chain(self.indices.iter_mut()) {
            gpu.destroy_host_buffer(buffer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_is_placed_as_large_as_fits_in_the_middle() {
        // A 1280x720 layout on a 16:9 picture letterboxed in an ultrawide window.
        let (origin, scale) = placement([440.0, 0.0, 3000.0, 1440.0], [1280.0, 720.0]);
        assert_eq!(scale, 2.0);
        assert_eq!(origin, [440.0, 0.0]);
        // On a taller picture it fits across and sits in the middle.
        let (origin, scale) = placement([0.0, 0.0, 1280.0, 960.0], [1280.0, 720.0]);
        assert_eq!(scale, 1.0);
        assert_eq!(origin, [0.0, 120.0]);
    }

    #[test]
    fn scissors_are_whole_pixels_inside_the_canvas() {
        let extent = vk::Extent2D { width: 1920, height: 1080 };
        let clip = egui::Rect::from_min_max(egui::pos2(-10.0, 100.2), egui::pos2(500.4, 2000.0));
        let s = scissor(clip, [0.0, 0.0], 1.5, extent).unwrap();
        assert_eq!((s.offset.x, s.offset.y), (0, 150));
        assert_eq!((s.extent.width, s.extent.height), (751, 930));
        // Off the canvas, or empty: nothing to draw.
        let off = egui::Rect::from_min_max(egui::pos2(2000.0, 0.0), egui::pos2(2100.0, 10.0));
        assert!(scissor(off, [0.0, 0.0], 1.0, extent).is_none());
    }

    #[test]
    fn egui_vertices_are_the_layout_the_pipeline_reads() {
        assert_eq!(std::mem::size_of::<Vertex>(), 20);
        let v = Vertex { pos: egui::pos2(1.0, 2.0), uv: egui::pos2(3.0, 4.0), color: egui::Color32::from_rgba_premultiplied(5, 6, 7, 8) };
        let bytes: &[u8] = bytemuck::bytes_of(&v);
        assert_eq!(&bytes[..4], &1.0f32.to_le_bytes());
        assert_eq!(&bytes[8..12], &3.0f32.to_le_bytes());
        assert_eq!(&bytes[16..], &[5, 6, 7, 8]);
    }

    #[test]
    fn a_colour_picture_is_written_as_its_pixels_bytes() {
        let pixels = vec![egui::Color32::from_rgba_premultiplied(1, 2, 3, 4), egui::Color32::from_rgba_premultiplied(250, 9, 0, 255)];
        let image = egui::ColorImage { size: [2, 1], pixels };
        let picture = ImageData::Color(std::sync::Arc::new(image.clone()));
        assert_eq!(bytemuck::cast_slice::<_, u8>(&image.pixels), &bytes_of(&picture)[..]);
        assert_eq!(bytes_of(&picture), vec![1, 2, 3, 4, 250, 9, 0, 255]);
    }

    #[test]
    fn font_coverage_becomes_premultiplied_white() {
        let font = egui::epaint::FontImage { size: [2, 1], pixels: vec![0.0, 1.0] };
        assert_eq!(bytes_of(&ImageData::Font(font)), vec![0, 0, 0, 0, 255, 255, 255, 255]);
    }
}
