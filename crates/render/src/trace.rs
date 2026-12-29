//! Path tracing, on the graphics card (see PLAN.md, "Path tracing", and the shaders
//! pathtrace.wgsl and denoise.wgsl).
//!
//! Each frame the renderer hands over the scene: the game's solid draws of its 3D world in the
//! main camera's view, as [`Record`]s, with the textures and samplers they use. Here their
//! triangles are put in the camera's eye space on the GPU (`cs_scene`), into acceleration
//! structures built anew each frame (the scene changes all the time, and a frame between game
//! frames moves all of it); the sky is drawn all round the camera into a small picture
//! (`cs_sky`); what each pixel shows is found, and how much of the game's lights reaches it
//! (`cs_direct`); the layer seen through (`cs_layer`); then the light from around
//! (`cs_bounce`), for one pixel in four where the
//! game's own denoiser makes it whole again over time and space. The raster pass then draws
//! those surfaces lit by it (`traced_light` in uber.wgsl), the rest as ever.

use crate::gpu::{Allocator, Gpu, HostBuffer, Image, Result, TRACED_SAMPLERS, TRACED_TEXTURES};
use crate::renderer::FRAMES_IN_FLIGHT;
use ash::vk;
use sb4_gx::frame::Blocks;

static SHADER: &[u8] = include_bytes!("../shaders/pathtrace.spv");
static DENOISE: &[u8] = include_bytes!("../shaders/denoise.spv");

/// The tracer's compiled shaders: its pipelines are kept in the program's file of pipelines
/// with the drawing's, which is good for as long as none of the shaders has changed.
pub(crate) fn shaders() -> [&'static [u8]; 2] {
    [SHADER, DENOISE]
}

fn vk_err(what: &'static str) -> impl Fn(vk::Result) -> String {
    move |e| format!("path tracing: {what}: {e}")
}

/// Compiles the tracer's pipelines: the scene's, the sky's and the tracer's three (with `layout`),
/// the denoiser's three (with `denoise_layout`), and the two that tell which surfaces give light
/// of their own (`layout` again).
///
/// Into `cache`, the one the pipeline threads compile into (the program's file of them is made of it as the game ends: with a
/// null one, nowhere).
fn compile(
    d: &ash::Device,
    cache: vk::PipelineCache,
    layout: vk::PipelineLayout,
    denoise_layout: vk::PipelineLayout,
    info: Option<ash::amd::shader_info::Device>,
    with_guides: bool,
) -> Result<Vec<vk::Pipeline>> {
    let started = std::time::Instant::now();
    let module = |bytes: &[u8]| -> Result<vk::ShaderModule> {
        let code = ash::util::read_spv(&mut std::io::Cursor::new(bytes)).map_err(|e| format!("path tracing: read shader: {e}"))?;
        unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) }.map_err(vk_err("create shader module"))
    };
    // (Development aids: `SB4_PT_SHADER=<file>` traces with another build of pathtrace.spv, and
    // `SB4_PT_SHADER_B=<file>` makes a second pair of tracing pipelines of one, to time beside the first:
    // see `Timer`.)
    let read = |var: &str| {
        std::env::var_os(var).and_then(|path| match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) => {
                eprintln!("[render] path tracing: {}: {e}", path.to_string_lossy());
                None
            }
        })
    };
    let other = read("SB4_PT_SHADER");
    let second = read("SB4_PT_SHADER_B");
    let shader = module(other.as_deref().unwrap_or(SHADER))?;
    let mut modules = vec![shader];
    let made = module(DENOISE).and_then(|denoise| {
        modules.push(denoise);
        second.as_deref().map(module).transpose().map(|b| (denoise, b))
    });
    let (denoise, shader_b) = match made {
        Ok(m) => m,
        Err(e) => {
            for m in modules {
                unsafe { d.destroy_shader_module(m, None) };
            }
            return Err(e);
        }
    };
    // (The pipelines' last is whether they are the plain ones, which do without what DLSS Ray
    // Reconstruction denoises by (see `PLAIN_CONSTANT`): the one made for it, where the card has
    // it, is not specialised and does it all.)
    let mut entries = vec![
        (shader, c"cs_scene", layout, false),
        (shader, c"cs_sky", layout, false),
        (shader, c"cs_direct", layout, true),
        (shader, c"cs_bounce", layout, false),
        (denoise, c"cs_temporal", denoise_layout, false),
        (denoise, c"cs_filter", denoise_layout, false),
        (denoise, c"cs_finish", denoise_layout, false),
        (shader, c"cs_layer", layout, false),
        (shader, c"cs_material", layout, false),
        (shader, c"cs_material_end", layout, false),
        (shader, c"cs_layer_pick", layout, false),
        (shader, c"cs_layer_fix", layout, false),
    ];
    if with_guides {
        entries.push((shader, c"cs_direct", layout, false));
    }
    if let Some(b) = shader_b {
        entries.extend([
            (b, c"cs_direct", layout, true),
            (b, c"cs_bounce", layout, false),
            (b, c"cs_layer", layout, false),
            (b, c"cs_layer_pick", layout, false),
            (b, c"cs_layer_fix", layout, false),
        ]);
    }
    // Each pipeline is made in a thread of its own: the driver compiles those of one call one
    // after another (on a cold cache, the first start after an update, all six took 8.4 s: the
    // tracer most of it). On Linux no more at once than there is memory for: the long ones first,
    // the others in the threads that are done.
    type Made = (std::result::Result<vk::Pipeline, vk::Result>, f32);
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&n| ![c"cs_direct", c"cs_bounce", c"cs_layer", c"cs_layer_fix"].contains(&entries[n].1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut made: Vec<Made> = entries.iter().map(|_| (Err(vk::Result::ERROR_UNKNOWN), 0.0)).collect();
    let make = |n: usize| -> Made {
        let (module, name, layout, plain) = entries[n];
        let started = std::time::Instant::now();
        let entry = [vk::SpecializationMapEntry { constant_id: PLAIN_CONSTANT, offset: 0, size: 4 }];
        let on = 1u32.to_ne_bytes();
        let specialization = vk::SpecializationInfo::default().map_entries(&entry).data(&on);
        let mut stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(name);
        if plain {
            stage = stage.specialization_info(&specialization);
        }
        let info = vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout);
        let made = unsafe { d.create_compute_pipelines(cache, std::slice::from_ref(&info), None) };
        if started.elapsed() > std::time::Duration::from_millis(100) {
            crate::specialize::give_back();
        }
        (made.map(|p| p[0]).map_err(|(_, e)| e), started.elapsed().as_secs_f32())
    };
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..crate::specialize::beside(entries.len()))
            .map(|_| {
                scope.spawn(|| {
                    // (As the other compiling threads: the game's own go first.)
                    crate::specialize::lower_priority();
                    let mut mine = Vec::new();
                    while let Some(&n) = order.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        mine.push((n, make(n)));
                    }
                    mine
                })
            })
            .collect();
        for (n, pipeline) in threads.into_iter().flat_map(|t| t.join().unwrap_or_default()) {
            made[n] = pipeline;
        }
    });
    unsafe {
        d.destroy_shader_module(shader, None);
        d.destroy_shader_module(denoise, None);
        if let Some(b) = shader_b {
            d.destroy_shader_module(b, None);
        }
    }
    if let Some(&e) = made.iter().find_map(|(p, _)| p.as_ref().err()) {
        for p in made.iter().filter_map(|(p, _)| p.ok()) {
            unsafe { d.destroy_pipeline(p, None) };
        }
        return Err(vk_err("create compute pipelines")(e));
    }
    // (Development aid, `SB4_PT_STATS=<folder>`: what an AMD driver says of each pipeline's shader
    // (the registers a thread takes decide how many run at once; scratch memory is a spill), and
    // its code, in a file there.)
    if let (Some(info), Some(folder)) = (info.as_ref(), std::env::var_os("SB4_PT_STATS")) {
        for (n, ((_, name, _, _), (pipeline, _))) in entries.iter().zip(&made).enumerate() {
            let Ok(pipeline) = pipeline else { continue };
            let name = name.to_string_lossy();
            if let Ok(s) = unsafe { info.get_shader_info_statistics(*pipeline, vk::ShaderStageFlags::COMPUTE) } {
                let u = s.resource_usage;
                eprintln!(
                    "[render] path tracing: {name}: {} of {} vector registers, {} scalar, {} bytes of scratch, {} of local memory",
                    u.num_used_vgprs, s.num_available_vgprs, u.num_used_sgprs, u.scratch_mem_usage_in_bytes, u.lds_usage_size_in_bytes
                );
            }
            if let Ok(code) = unsafe { info.get_shader_info_disassembly(*pipeline, vk::ShaderStageFlags::COMPUTE) } {
                let _ = std::fs::write(std::path::Path::new(&folder).join(format!("{n}-{name}.txt")), code);
            }
        }
    }
    let each: Vec<String> = entries.iter().zip(&made).map(|((_, name, _, _), (_, s))| format!("{} {s:.2}", name.to_string_lossy())).collect();
    eprintln!("[render] path tracing: pipelines compiled in {:.2} s ({} s)", started.elapsed().as_secs_f32(), each.join(", "));
    let pipelines: Vec<vk::Pipeline> = made.into_iter().filter_map(|(p, _)| p.ok()).collect();
    Ok(pipelines)
}

/// The specialisation constant of pathtrace.wgsl's `pt_plain`.
const PLAIN_CONSTANT: u32 = 0x100;

/// What `warm_up` makes, given back when it is done (or fails half way).
struct Warm<'a> {
    d: &'a ash::Device,
    accel: &'a ash::khr::acceleration_structure::Device,
    buffers: Vec<(vk::Buffer, vk::DeviceMemory)>,
    structures: Vec<vk::AccelerationStructureKHR>,
    pool: vk::CommandPool,
}

impl Drop for Warm<'_> {
    fn drop(&mut self) {
        unsafe {
            if self.pool != vk::CommandPool::null() {
                self.d.destroy_command_pool(self.pool, None);
            }
            for &a in &self.structures {
                self.accel.destroy_acceleration_structure(a, None);
            }
            for &(b, m) in &self.buffers {
                self.d.destroy_buffer(b, None);
                self.d.free_memory(m, None);
            }
        }
    }
}

/// Has the driver build an acceleration structure of the kinds the tracer builds, in a command buffer that is
/// never submitted. A driver makes the programs that build them as the first build is recorded (on a Radeon RX 7900 XT,
/// with its cache cold, 0.8 s for the first of the bottom level and 0.45 s for the top level's, on the drawing thread at the first
/// traced picture): done here, on a thread of its own as the tracer is made, the first picture finds them made.
/// `integrated`: with those of structures that are fast to trace, which a chip with the processor's memory builds too.
fn warm_up(
    d: &ash::Device,
    accel: &ash::khr::acceleration_structure::Device,
    memory: &vk::PhysicalDeviceMemoryProperties,
    queue_family: u32,
    scratch_align: u64,
    integrated: bool,
) -> Result<()> {
    let started = std::time::Instant::now();
    let mut w = Warm { d, accel, buffers: Vec::new(), structures: Vec::new(), pool: vk::CommandPool::null() };
    let buffer = |w: &mut Warm, size: u64, usage: vk::BufferUsageFlags| -> Result<(vk::Buffer, vk::DeviceAddress)> {
        let usage = usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        let b = unsafe { d.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage).sharing_mode(vk::SharingMode::EXCLUSIVE), None) }
            .map_err(vk_err("warm up: create buffer"))?;
        let req = unsafe { d.get_buffer_memory_requirements(b) };
        let wanted = vk::MemoryPropertyFlags::DEVICE_LOCAL;
        let found = (0..memory.memory_type_count).find(|&i| req.memory_type_bits & (1 << i) != 0 && memory.memory_types[i as usize].property_flags.contains(wanted));
        let Some(type_index) = found else {
            unsafe { d.destroy_buffer(b, None) };
            return Err("path tracing: warm up: no device-local memory".into());
        };
        let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let alloc = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(type_index).push_next(&mut flags);
        let m = match unsafe { d.allocate_memory(&alloc, None) } {
            Ok(m) => m,
            Err(e) => {
                unsafe { d.destroy_buffer(b, None) };
                return Err(vk_err("warm up: allocate memory")(e));
            }
        };
        w.buffers.push((b, m));
        unsafe { d.bind_buffer_memory(b, m, 0) }.map_err(vk_err("warm up: bind memory"))?;
        Ok((b, unsafe { d.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(b)) }))
    };
    use vk::AccelerationStructureTypeKHR as Kind;
    let build_input = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
    // (Builds of three kinds, in one call as the tracer builds its parts: a driver may have other programs for large ones, and for
    // many geometries.) The triangles of each geometry.
    let variants: [Vec<u32>; 3] = [vec![1, 1], vec![100_000, 50_000], vec![1_000; 100]];
    let (_, vertices) = buffer(&mut w, 150_000 * 36, build_input)?;
    // (Both of the geometry flags the scene's draws have, as the tracer's own builds have them.)
    let geometry = |flags| {
        let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
            .vertex_format(vk::Format::R32G32B32_SFLOAT)
            .vertex_data(vk::DeviceOrHostAddressConstKHR { device_address: vertices })
            .vertex_stride(12)
            .max_vertex(150_000 * 3 - 1)
            .index_type(vk::IndexType::NONE_KHR);
        vk::AccelerationStructureGeometryKHR::default().geometry_type(vk::GeometryTypeKHR::TRIANGLES).geometry(vk::AccelerationStructureGeometryDataKHR { triangles }).flags(flags)
    };
    let kinds = [vk::GeometryFlagsKHR::OPAQUE, vk::GeometryFlagsKHR::NO_DUPLICATE_ANY_HIT_INVOCATION];
    let geometries: Vec<Vec<vk::AccelerationStructureGeometryKHR>> = variants.iter().map(|v| (0..v.len()).map(|i| geometry(kinds[i % 2])).collect()).collect();
    let ranges: Vec<Vec<vk::AccelerationStructureBuildRangeInfoKHR>> =
        variants.iter().map(|v| v.iter().map(|&n| vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(n)).collect()).collect();
    let (instances, instances_address) = buffer(&mut w, 64, vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR)?;
    let _ = instances;
    let structure = |w: &mut Warm, size: u64, kind| -> Result<vk::AccelerationStructureKHR> {
        let size = size.next_multiple_of(256);
        let (storage, _) = buffer(w, size, vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR)?;
        let made = unsafe { accel.create_acceleration_structure(&vk::AccelerationStructureCreateInfoKHR::default().buffer(storage).size(size).ty(kind), None) }
            .map_err(vk_err("warm up: create acceleration structure"))?;
        w.structures.push(made);
        Ok(made)
    };
    w.pool = unsafe { d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(queue_family).flags(vk::CommandPoolCreateFlags::TRANSIENT), None) }
        .map_err(vk_err("warm up: create command pool"))?;
    let kinds = [vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_BUILD, vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE];
    for &flags in &kinds[..if integrated { 2 } else { 1 }] {
        // Each with its structure and its place in the scratch memory.
        let mut blas = Vec::new();
        let mut scratch_size = 0u64;
        for (geometries, counts) in geometries.iter().zip(&variants) {
            let info = vk::AccelerationStructureBuildGeometryInfoKHR::default().ty(Kind::BOTTOM_LEVEL).flags(flags).mode(vk::BuildAccelerationStructureModeKHR::BUILD).geometries(geometries);
            let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
            unsafe { accel.get_acceleration_structure_build_sizes(vk::AccelerationStructureBuildTypeKHR::DEVICE, &info, counts, &mut sizes) };
            blas.push((info, structure(&mut w, sizes.acceleration_structure_size, Kind::BOTTOM_LEVEL)?, scratch_size));
            scratch_size = (scratch_size + sizes.build_scratch_size).next_multiple_of(scratch_align.max(1));
        }
        let tlas_geometry = [vk::AccelerationStructureGeometryKHR::default().geometry_type(vk::GeometryTypeKHR::INSTANCES).geometry(vk::AccelerationStructureGeometryDataKHR {
            instances: vk::AccelerationStructureGeometryInstancesDataKHR::default().data(vk::DeviceOrHostAddressConstKHR { device_address: instances_address }),
        })];
        let tlas_info = vk::AccelerationStructureBuildGeometryInfoKHR::default().ty(Kind::TOP_LEVEL).flags(flags).mode(vk::BuildAccelerationStructureModeKHR::BUILD).geometries(&tlas_geometry);
        let mut tlas_sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        unsafe { accel.get_acceleration_structure_build_sizes(vk::AccelerationStructureBuildTypeKHR::DEVICE, &tlas_info, &[1], &mut tlas_sizes) };
        let tlas = structure(&mut w, tlas_sizes.acceleration_structure_size, Kind::TOP_LEVEL)?;
        let (_, scratch) = buffer(&mut w, scratch_size.max(tlas_sizes.build_scratch_size) + scratch_align, vk::BufferUsageFlags::STORAGE_BUFFER)?;
        let scratch = scratch.next_multiple_of(scratch_align.max(1));
        let cmd = unsafe { d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(w.pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1)) }
            .map_err(vk_err("warm up: allocate command buffer"))?[0];
        unsafe {
            d.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(vk_err("warm up: begin"))?;
            let infos: Vec<_> = blas.iter().map(|&(info, to, at)| info.dst_acceleration_structure(to).scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch + at })).collect();
            let part_ranges: Vec<&[vk::AccelerationStructureBuildRangeInfoKHR]> = ranges.iter().map(|r| &r[..]).collect();
            accel.cmd_build_acceleration_structures(cmd, &infos, &part_ranges);
            // (The top level's scratch is the first part's: written again, not only read.)
            let barrier = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::ACCELERATION_STRUCTURE_BUILD_KHR)
                .src_access_mask(vk::AccessFlags2::ACCELERATION_STRUCTURE_WRITE_KHR)
                .dst_stage_mask(vk::PipelineStageFlags2::ACCELERATION_STRUCTURE_BUILD_KHR)
                .dst_access_mask(vk::AccessFlags2::ACCELERATION_STRUCTURE_READ_KHR | vk::AccessFlags2::ACCELERATION_STRUCTURE_WRITE_KHR);
            d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[barrier]));
            let tlas_info = tlas_info.dst_acceleration_structure(tlas).scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch });
            accel.cmd_build_acceleration_structures(cmd, &[tlas_info], &[&[vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(1)][..]]);
            d.end_command_buffer(cmd).map_err(vk_err("warm up: end"))?;
        }
    }
    if sb4_perf::logging() {
        eprintln!("[render] path tracing: the driver's acceleration structure builds made ahead in {:.0} ms", started.elapsed().as_secs_f32() * 1000.0);
    }
    Ok(())
}

/// Buffers of kept geometry the tracer reads at once (a draw in another is drawn as ever), and
/// the slot of the frame's own vertices and indices.
pub const GEOMETRY_BUFFERS: usize = 16;
pub const FRAME_BUFFER: u32 = GEOMETRY_BUFFERS as u32;
/// The storage buffers in the tracer's descriptor set: nine of one, and the two arrays of geometry.
pub const STORAGE_BUFFERS: u32 = 9 + 2 * (GEOMETRY_BUFFERS as u32 + 1);

/// How the scene's draws are told apart: solid surfaces culled on one side, solid surfaces
/// drawn on both, the sky, what is seen through (blended by its alpha over what is behind, not
/// written to depth: grass cards, leaves, smoke, particles), which hides what is behind it where
/// its alpha is half or more, and the game's glows (added to what is behind, not written to
/// depth: a lamp's halo, sparkles), which hide nothing and light what is near them. Last, solid
/// surfaces the game cuts to what stands in some volumes after it has drawn them (see
/// `renderer::cuts_by_alpha`): lit as the others where they are seen, but met by no other ray, as
/// what is cut off them is not there.
pub const ONE_SIDED: usize = 0;
pub const TWO_SIDED: usize = 1;
pub const SKY: usize = 2;
pub const SEE_THROUGH: usize = 3;
pub const GLOWS: usize = 4;
pub const CUT_OFF: usize = 5;
pub const PARTS: usize = 6;

/// The layer seen through is traced for every this many pixels each way (pathtrace.wgsl's
/// `LAYER_STEP`, which says what is traced for the others), and then for those pixels where the
/// traced ones round them disagree.
const LAYER_STEP: u32 = 2;

/// Where `layer_work` (pathtrace.wgsl) is in the buffer of what each pixel met, after the pixels'
/// records, and how many bytes it is: the pixels picked, the groups of the dispatch that traces
/// them, eight words for each traced pixel, and a word for every other pixel at the most.
const LAYER_ALIGN: u64 = 256;
/// The words of `layer_work` before the traced pixels' results (pathtrace.wgsl's `LAYER_HEAD`).
const LAYER_HEAD: u32 = 16;
fn layer_work_at(width: u32, rows: u32) -> (u64, u64) {
    let pixels = u64::from(width) * u64::from(rows);
    let traced = u64::from(width.div_ceil(LAYER_STEP)) * u64::from(rows.div_ceil(LAYER_STEP));
    ((pixels * MET_BYTES).next_multiple_of(LAYER_ALIGN), (u64::from(LAYER_HEAD) + traced * 8 + pixels) * 4)
}

/// What `cs_direct` keeps of each pixel's first surface (pathtrace.wgsl's `Met`).
const MET_BYTES: u64 = 20;

/// [`Record::flags`]: the draw's alpha test cuts its shape out; its faces are the other way round;
/// where it was in the picture before is in its blocks.
pub const ALPHA_TESTED: u32 = 1;
pub const TURNED: u32 = 2;
pub const KNOWN_BEFORE: u32 = 4;
/// The game's lights light it (its colour is not all its light).
pub const LIT: u32 = 8;
/// It is seen through (see [`SEE_THROUGH`]).
pub const SEEN_THROUGH: u32 = 16;
/// A glow (see [`GLOWS`]) added by its alpha (else as it is).
pub const GLOW_BY_ALPHA: u32 = 32;
/// Of [`REFLECTS_ONLY`]: drawn over the view, not in the world (see `renderer::over_the_view`):
/// it reflects nothing (pathtrace.wgsl's `VIEW_PLANE`).
pub const OVER_THE_VIEW: u32 = 64;
/// A rope or a ribbon the game draws as it goes: it does not shade itself (pathtrace.wgsl's
/// `not_by`).
pub const NOT_BY_ITSELF: u32 = 128;
/// Seen through and showing a copy of the screen (water, ice): in the scene for what it reflects
/// alone, which the raster pass adds to it, as it is (pathtrace.wgsl's `see_through_light`). No
/// other ray meets it.
pub const REFLECTS_ONLY: u32 = 256;
/// Solid (not cut out by an alpha test) and not lit by the game's lights, but mixed with what is
/// behind by its alpha: glass, where that is less than whole, which reflects what is around it
/// (pathtrace.wgsl's `surface`).
pub const MIXED: u32 = 512;
/// A solid surface (of [`ONE_SIDED`], [`TWO_SIDED`] or [`CUT_OFF`]): one that may be told to give
/// light of its own (pathtrace.wgsl's `cs_material`).
pub const SOLID: u32 = 1024;
/// Its textures move over it (see `renderer::texture_placing`): one of the signs of a surface that
/// gives light of its own, with its colour.
pub const MOVING: u32 = 2048;
/// From this bit up, thirteen bits: the draw's lights as pathtrace.wgsl's `direct_light` takes them
/// (see `renderer::told_lights`).
pub const LIGHTS_SHIFT: u32 = 12;
/// One of Mario's own models, as the game marks them (see `PLAYER_MARK` in renderer.rs): while
/// he is in the air ([`Scene::player_air`]) his triangles are not opaque, and the shadows he
/// casts on what is not him go over to the game's own (pathtrace.wgsl's `PLAYER`).
pub const PLAYER: u32 = 1 << 31;

/// What a record takes in pathtrace.wgsl's `emits`, in bytes.
const EMITS_SIZE: u64 = 32;

/// The corners (three a triangle) up to which a chip with the processor's memory has its
/// structures made to be fast to trace.
const FAST_TO_TRACE: u32 = 250_000;

/// No record (see [`Scene::light_record`]).
pub const NO_RECORD: u32 = u32::MAX;

/// The sky's picture all round the camera, a side.
const SKY_SIZE: u32 = 64;

/// A draw of the scene, as pathtrace.wgsl reads it.
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct Record {
    pub blocks: Blocks,
    pub vertex_buffer: u32,
    pub index_buffer: u32,
    pub first_vertex: u32,
    pub first_index: u32,
    pub first_corner: u32,
    pub corners: u32,
    /// Where its corners' vertex work is in the scene's (see pathtrace.wgsl's `made`), in words,
    /// and how many words a corner's takes: 11, and 3 for each texture coordinate it makes, and 3 last
    /// for where the corner was in the picture before (clip space: x, y and w).
    pub first_made: u32,
    pub made_words: u32,
    pub units: [u32; 8],
    pub flags: u32,
    /// What its surface is made of beside its colour, where that is told (see
    /// `crate::materials`): the slots of its normal map (low half) and its material map in the
    /// scene's textures, 0 for none; then the maps' sampler's slot and what `materials::word`
    /// has; then its roughness (low byte) and how much of a metal it is, 0-255 each.
    pub material: [u32; 3],
}

/// What `cs_scene`, `cs_sky`, `cs_direct` and `cs_bounce` are told (pathtrace.wgsl's `Trace`).
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
struct Constants {
    view: [f32; 4],
    projection: [f32; 4],
    jitter: [f32; 2],
    width: u32,
    height: u32,
    frame: u32,
    bounces: u32,
    flags: u32,
    records: u32,
    corners: u32,
    light_gain: f32,
    sky_gain: f32,
    pixel_angle: f32,
    light_record: u32,
    jitter_before: [f32; 2],
    paths: u32,
    glow_record: u32,
    rate: u32,
    phase: u32,
    glows: u32,
    // (At 112 bytes: a four-float vector's own place, as WGSL lays it.)
    sun_turn: [f32; 4],
}

const _: () = assert!(std::mem::offset_of!(Constants, sun_turn) % 16 == 0 && std::mem::size_of::<Constants>() <= 128);

/// What the denoiser's passes are told (denoise.wgsl's `Denoise`).
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
struct DenoiseConstants {
    width: u32,
    height: u32,
    step: u32,
    flags: u32,
    rate: u32,
    phase: u32,
    spare: [u32; 2],
    ray: [f32; 4],
}

/// The order the pixels of each two by two have the light from around traced in, a picture each
/// (across, then down): no two in a row are side by side.
const PHASES: [u32; 4] = [0, 3, 1, 2];

/// From a pixel to its place in eye space a unit in front of the camera, for the denoiser
/// (denoise.wgsl's `Denoise::ray`): the way back of `camera_ray` in pathtrace.wgsl.
fn pixel_ray(view: [f32; 4], projection: [f32; 4], jitter: [f32; 2]) -> [f32; 4] {
    let [x, y, w, h] = view.map(f64::from);
    let [p0, p1, p2, p3] = projection.map(f64::from);
    let [jx, jy] = jitter.map(f64::from);
    let across = 2.0 / (w * p0);
    let left = ((0.5 - x) * 2.0 / w - 1.0 - jx + p1) / p0;
    let down = -2.0 / (h * p2);
    let top = (-((0.5 - y) * 2.0 / h - 1.0 - jy) + p3) / p2;
    [across as f32, left as f32, down as f32, top as f32]
}

/// The light traced, as the raster pass reads it (see [`Tracer::light_views`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightViews {
    pub diffuse: vk::ImageView,
    pub specular: vk::ImageView,
    pub see_through: vk::ImageView,
}

/// The frame's scene, as the renderer found it.
pub struct Scene {
    /// Its draws: those of [`ONE_SIDED`], then [`TWO_SIDED`], then [`SKY`], then
    /// [`SEE_THROUGH`], then [`GLOWS`], then [`CUT_OFF`], each list's corners following on from the
    /// one before's.
    pub records: Vec<Record>,
    /// How many of each.
    pub parts: [u32; PARTS],
    /// The textures and samplers the records' units name.
    pub views: Vec<vk::ImageView>,
    pub samplers: Vec<vk::Sampler>,
    /// The main camera's viewport in render-target pixels, and its projection (registers
    /// 0x20-0x23).
    pub view: [f32; 4],
    pub projection: [f32; 4],
    /// This picture's shift, in normalised device coordinates (see `jitter_shift`).
    pub jitter: [f32; 2],
    /// The picture before was of the same scene: the light traced for it may be kept.
    pub continued: bool,
    /// The record whose lights light the scene's surfaces the game does not light (pathtrace.wgsl's
    /// `scene_light`), or [`NO_RECORD`].
    pub light_record: u32,
    /// The turn (a quaternion: x, y, z, w) from where the game's main light is now to where the
    /// shadows are cast from (see `Renderer::steady_sun`): no turn is [0, 0, 0, 1].
    pub sun_turn: [f32; 4],
    /// How far Mario's shadow has gone over to the game's own as he is in the air, 0 to 63 (see
    /// [`PLAYER`]).
    pub player_air: u32,
    /// The buffers the records name.
    pub consts: vk::Buffer,
    pub geometry: [(vk::Buffer, vk::Buffer); GEOMETRY_BUFFERS],
    pub frame_geometry: (vk::Buffer, vk::Buffer),
}

/// How the tracer is set (see `sb4_render::Settings`).
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub bounces: u32,
    /// How many paths a pixel's light from around is the average of, 1 to 4 (a development aid,
    /// `SB4_PT_PATHS`: one, unless set).
    pub paths: u32,
    /// The light from around is traced for one pixel of each `rate` by `rate` (1 or 2).
    pub rate: u32,
    /// What to show instead of the light, a development aid (`SB4_PT_DEBUG`, see `cs_direct`),
    /// plus what to leave out, to time it: 16 the layer seen through, 32 the glows, 64 what is
    /// seen through in shadow rays (and 128, in the renderer, the draws seen through and the
    /// glows from the scene), 256 what is cut out (alpha tested) in the shadow rays of the
    /// surfaces paths meet, 512 what is cut out in the paths' rays, 1024 shadow rays past 600
    /// units from the surfaces paths meet, 2048 all their shadow rays, 4096 the chance that ends
    /// paths past their first surface, 8192 the colour of the first surface a path meets, 16384
    /// that of what the pixel shows (for Ray Reconstruction's guides), 32768 the shadow rays of
    /// what the pixel shows, 65536 reflections, 131072 what is cut out in the camera's rays.
    pub debug: u32,
    /// The ray tracer's front faces look counterclockwise from where a ray comes from, in the
    /// eye space the scene is in (x right, y up, looking down -z), where the console's look
    /// clockwise from the camera. Vulkan has it so, which the debug view `SB4_PT_DEBUG=2` showed
    /// (all red without it); `SB4_PT_FLIP=0` takes it back, to check another driver with.
    pub flip: bool,
    pub light_gain: f32,
    pub sky_gain: f32,
    /// Denoise (else the light is shown as traced, a sample a pixel).
    pub denoise: bool,
    /// Write what DLSS Ray Reconstruction denoises by ([`Tracer::guides`]).
    pub guides: bool,
    /// Where the light is not denoised (for DLSS Ray Reconstruction, which is given it as
    /// traced), denoise it besides for the pictures drawn by it that are not traced (see
    /// [`Tracer::between_views`]). (The upscaler's pictures between two of Ray
    /// Reconstruction's, the last it made moved on, are as drawn where that had nothing, at the
    /// edges of what moved and what came into sight: as traced, the light there was speckled.)
    pub between: bool,
}

/// What [`Tracer::new`] has made so far: let go of if a later step fails.
#[derive(Default)]
struct Partly {
    set_layouts: Vec<vk::DescriptorSetLayout>,
    layouts: Vec<vk::PipelineLayout>,
    /// (Their descriptor sets go with them.)
    pools: Vec<vk::DescriptorPool>,
    sampler: Option<vk::Sampler>,
    buffers: Vec<Buffer>,
}

impl Partly {
    fn undo(&mut self, gpu: &Gpu) {
        let d = &gpu.device;
        for buffer in self.buffers.drain(..) {
            buffer.destroy(gpu);
        }
        unsafe {
            if let Some(sampler) = self.sampler.take() {
                d.destroy_sampler(sampler, None);
            }
            for pool in self.pools.drain(..) {
                d.destroy_descriptor_pool(pool, None);
            }
            for layout in self.layouts.drain(..) {
                d.destroy_pipeline_layout(layout, None);
            }
            for set_layout in self.set_layouts.drain(..) {
                d.destroy_descriptor_set_layout(set_layout, None);
            }
        }
    }
}

/// A buffer in the graphics card's memory, with its address.
struct Buffer {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    size: u64,
    address: vk::DeviceAddress,
}

impl Buffer {
    fn new(gpu: &Gpu, size: u64, usage: vk::BufferUsageFlags) -> Result<Buffer> {
        let d = &gpu.device;
        let usage = usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        let buffer = unsafe { d.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage).sharing_mode(vk::SharingMode::EXCLUSIVE), None) }
            .map_err(vk_err("create buffer"))?;
        let req = unsafe { d.get_buffer_memory_requirements(buffer) };
        let Some(type_index) = gpu.memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL) else {
            unsafe { d.destroy_buffer(buffer, None) };
            return Err("path tracing: no device-local memory".into());
        };
        let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let alloc = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(type_index).push_next(&mut flags);
        let memory = match unsafe { d.allocate_memory(&alloc, None) } {
            Ok(m) => m,
            Err(e) => {
                unsafe { d.destroy_buffer(buffer, None) };
                return Err(vk_err("allocate memory")(e));
            }
        };
        if let Err(e) = unsafe { d.bind_buffer_memory(buffer, memory, 0) } {
            unsafe {
                d.destroy_buffer(buffer, None);
                d.free_memory(memory, None);
            }
            return Err(vk_err("bind memory")(e));
        }
        let address = unsafe { d.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buffer)) };
        Ok(Buffer { buffer, memory, size, address })
    }

    fn destroy(&self, gpu: &Gpu) {
        unsafe {
            gpu.device.destroy_buffer(self.buffer, None);
            gpu.device.free_memory(self.memory, None);
        }
    }
}

/// An acceleration structure and the buffer it lives in.
struct Accel {
    handle: vk::AccelerationStructureKHR,
    buffer: Buffer,
    address: vk::DeviceAddress,
}

impl Accel {
    fn new(gpu: &Gpu, size: u64, kind: vk::AccelerationStructureTypeKHR) -> Result<Accel> {
        let rt = gpu.ray_tracing.as_ref().ok_or("path tracing: no ray tracing")?;
        let buffer = Buffer::new(gpu, size, vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR)?;
        let info = vk::AccelerationStructureCreateInfoKHR::default().buffer(buffer.buffer).size(size).ty(kind);
        let handle = match unsafe { rt.accel.create_acceleration_structure(&info, None) } {
            Ok(h) => h,
            Err(e) => {
                buffer.destroy(gpu);
                return Err(vk_err("create acceleration structure")(e));
            }
        };
        let address = unsafe {
            rt.accel.get_acceleration_structure_device_address(&vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(handle))
        };
        Ok(Accel { handle, buffer, address })
    }

    fn destroy(&self, gpu: &Gpu) {
        if let Some(rt) = &gpu.ray_tracing {
            unsafe { rt.accel.destroy_acceleration_structure(self.handle, None) };
        }
        self.buffer.destroy(gpu);
    }
}

/// What is let go of once the frames that may still use it are done.
enum Garbage {
    Buffer(Buffer),
    Accel(Accel),
    Image(Image),
}

/// The pictures the tracer writes: as wide as the render target and of as many rows as the
/// scene's camera draws on (see [`rows_of`]).
struct Targets {
    /// The render target's size, and the rows of it the pictures have.
    extent: vk::Extent2D,
    rows: u32,
    /// The light from around and the specular light are traced for one pixel of each `rate` by
    /// `rate`: their two pictures are as much smaller.
    rate: u32,
    /// The light traced this frame: the game's lights' part, then the light from around and the
    /// specular light of the pixels they were traced for (see pathtrace.wgsl's `out_around`), and
    /// that of the nearest surface seen through (`out_see_through`: twice as wide, with what it
    /// reflects in the right half).
    direct: Image,
    around: Image,
    specular: Image,
    see_through: Image,
    /// What the surface each pixel shows is made of does to its light (pathtrace.wgsl's
    /// `out_shade` and `out_highlight`), which the denoiser's last pass multiplies in.
    shade: Image,
    highlight: Image,
    /// What each pixel shows (pathtrace.wgsl's `met`).
    met: Buffer,
    /// Normal and depth (see pathtrace.wgsl's `out_guide`), this frame's and the last, and where
    /// each pixel's surface was in the picture before (`out_motion`).
    guide: [Image; 2],
    motion: Image,
    /// The light the raster pass reads: what a surface's colour multiplies, and what is added.
    shown: [Image; 2],
    /// What the game's own denoiser keeps, made when it first runs (with DLSS Ray Reconstruction
    /// it does only for the pictures between two traced: twelve pictures it has no use for
    /// otherwise).
    history: Option<History>,
    /// The light as `shown`, denoised, for the pictures that are not traced where `shown` is as
    /// traced (see [`Options::between`]): made when first wanted.
    between: Option<[Image; 2]>,
}

/// The game's own denoiser's pictures (see [`Targets::history`]).
struct History {
    /// The light gathered over the frames, this frame's and the last: from around and specular,
    /// the game's lights' part, and its moments, for how much it varies.
    light: [[Image; 2]; 2],
    lights: [Image; 2],
    moments: [Image; 2],
    /// Where the spatial filter's steps go back and forth.
    filter: [[Image; 2]; 2],
}

impl History {
    fn images(&self) -> impl Iterator<Item = &Image> {
        self.light.iter().flatten().chain(&self.lights).chain(&self.moments).chain(self.filter.iter().flatten())
    }
}

impl Targets {
    fn images(&self) -> impl Iterator<Item = &Image> {
        [&self.direct, &self.around, &self.specular, &self.see_through, &self.shade, &self.highlight, &self.motion]
            .into_iter()
            .chain(&self.guide)
            .chain(&self.shown)
            .chain(self.history.iter().flat_map(History::images))
            .chain(self.between.iter().flatten())
    }
}

/// Guides that change nothing of the picture DLSS Ray Reconstruction is given: albedo white, no
/// specular, a normal facing the camera and a rough surface.
const NEUTRAL_GUIDES: [[f32; 4]; 3] = [[1.0, 1.0, 1.0, 1.0], [0.0; 4], [0.0, 0.0, 1.0, 1.0]];

/// The rows of a render target of `extent` that a camera whose viewport there is `view` (x, y,
/// width, height) draws on: the tracer's pictures hold those, and its passes go over those. (The
/// console's own picture is 528 lines and the game draws on 456 of them: traced whole, a seventh
/// of every pass and of every picture was for rows nothing shows.)
fn rows_of(view: [f32; 4], extent: vk::Extent2D) -> u32 {
    let bottom = view[1].max(view[1] + view[3]).ceil();
    if bottom >= 1.0 && bottom < extent.height as f32 { bottom as u32 } else { extent.height.max(1) }
}

pub struct Tracer {
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    pool: vk::DescriptorPool,
    sets: [vk::DescriptorSet; FRAMES_IN_FLIGHT],
    scene_pipeline: vk::Pipeline,
    /// `cs_material`'s and `cs_material_end`'s: which of the scene's draws give light of their own.
    material_pipelines: [vk::Pipeline; 2],
    sky_pipeline: vk::Pipeline,
    /// `cs_direct`'s, `cs_bounce`'s, `cs_layer`'s, `cs_layer_pick`'s and `cs_layer_fix`'s.
    trace_pipelines: [vk::Pipeline; 5],
    /// (Development aid: the second five, `SB4_PT_SHADER_B`'s, or null.)
    trace_pipelines_b: [vk::Pipeline; 5],
    /// The light's direct pipeline for DLSS Ray Reconstruction (where the card has it).
    guides_pipeline: vk::Pipeline,
    with_guides: bool,
    denoise_set_layout: vk::DescriptorSetLayout,
    denoise_layout: vk::PipelineLayout,
    denoise_pool: vk::DescriptorPool,
    /// A set for each frame in flight and each pass that reads other pictures than the last.
    denoise_sets: [[vk::DescriptorSet; DENOISE_SETS]; FRAMES_IN_FLIGHT],
    temporal_pipeline: vk::Pipeline,
    filter_pipeline: vk::Pipeline,
    finish_pipeline: vk::Pipeline,
    /// The pipelines above (null till then), being compiled on a thread of their own: the path
    /// tracer's is large, and takes seconds the first time (the driver keeps it after).
    compiling: Option<std::thread::JoinHandle<Result<Vec<vk::Pipeline>>>>,
    /// The driver's own programs for building acceleration structures being made (see [`warm_up`]).
    warming: Option<std::thread::JoinHandle<()>>,
    sampler: vk::Sampler,
    records: [Option<HostBuffer>; FRAMES_IN_FLIGHT],
    /// The instances of the parts' structures, written by the command buffer (the structure's
    /// build reads them by address, which host memory here does not have).
    instances: [Option<Buffer>; FRAMES_IN_FLIGHT],
    corners: Option<Buffer>,
    /// Each corner's vertex work (see pathtrace.wgsl's `made`).
    made: Option<Buffer>,
    /// How much each record gives light of its own, the colour it was told by and what the
    /// game's glows on it add (see pathtrace.wgsl's `emits`): eight floats each.
    emits: Option<Buffer>,
    /// What `cs_material`'s threads add up for each record (pathtrace.wgsl's `gathered`).
    gathered: Option<Buffer>,
    scratch: Option<Buffer>,
    blas: [Option<Accel>; PARTS],
    tlas: Option<Accel>,
    sky: Option<Image>,
    targets: Option<Targets>,
    /// What DLSS Ray Reconstruction denoises by: albedo, specular albedo, normal and roughness,
    /// each as large as the render target. Made when first written (see [`Options::guides`]).
    guides: Option<(vk::Extent2D, [Image; 3])>,
    /// The frame the pictures were last made for other rows of the render target, and whether
    /// they have all of its rows for good: a scene whose cameras take turns, each drawing on
    /// other rows, would have them made again for every picture.
    rows_changed: Option<u64>,
    rows_all: bool,
    /// Images not yet moved out of their first layout.
    fresh: Vec<vk::Image>,
    garbage: Vec<(u64, Garbage)>,
    /// Frames traced, and which of the two denoised pictures is this frame's.
    frame: u64,
    /// The last frame was traced (its pictures hold light).
    last: bool,
    /// The last frame was traced, whoever denoised it.
    went_on: bool,
    /// The pictures of the light shown (`Targets::shown`) hold a frame's.
    shown: bool,
    /// And those for the pictures between (`Targets::between`) hold the same frame's, denoised.
    between: bool,
    /// The last frame's shift (see [`Scene::jitter`]).
    jitter_before: [f32; 2],
    /// A small buffer in the place of geometry buffers there are none of.
    stand_in: Buffer,
    /// How much of what is seen the game's lights reach (pathtrace.wgsl's `openness`).
    openness: Buffer,
    /// Development aid (`SB4_PT_EMITS`): `emits` as it was copied back at a frame, with each of
    /// that frame's records' flags and corners, said in the log once the copy is done.
    emits_said: Option<(HostBuffer, u64, Vec<(u32, u32)>)>,
    /// Development aid (`SB4_PT_LAYER`): the head of `layer_work` as it was copied back at a frame,
    /// with the number of pixels of the picture, said in the log once the copy is done.
    layer_said: Option<(HostBuffer, u64, u32)>,
    /// It holds nothing yet: whatever was in its memory, which the first frame traced clears. (Its
    /// counts and averages go on from the picture before's: from numbers that are none, they
    /// stayed none.)
    openness_fresh: bool,
    /// Development aid (`SB4_TRACE_TIMER`): the card's time for each of the passes.
    timer: Option<Timer>,
    /// The sizes last asked of the driver for each part's structure, and for the scene's (last),
    /// with what they were worked out from: asked again only when that changes (see [`Sized`]).
    sized: [Option<Sized>; PARTS + 1],
}

/// What a structure's build sizes were worked out from, and they: the build's flags, and each
/// draw's corners and geometry flags (all the sizes depend on: not where its corners are). For
/// the scene's structure, its flags alone (it has a place for each part, filled or not).
struct Sized {
    flags: vk::BuildAccelerationStructureFlagsKHR,
    shape: Vec<(u32, u32)>,
    size: u64,
    scratch: u64,
}

impl Sized {
    /// The sizes of a structure of `shape` built with `flags`, as last asked (`last`), or asked of
    /// the driver by `ask` and kept in `last`.
    fn of(last: &mut Option<Sized>, flags: vk::BuildAccelerationStructureFlagsKHR, shape: Vec<(u32, u32)>, ask: impl FnOnce() -> vk::AccelerationStructureBuildSizesInfoKHR<'static>) -> (u64, u64) {
        if let Some(s) = last.as_ref().filter(|s| s.flags == flags && s.shape == shape) {
            return (s.size, s.scratch);
        }
        let sizes = ask();
        *last = Some(Sized { flags, shape, size: sizes.acceleration_structure_size, scratch: sizes.build_scratch_size });
        (sizes.acceleration_structure_size, sizes.build_scratch_size)
    }
}

/// The card's time for the tracer's passes, said in the log every few seconds (medians): with
/// `SB4_TRACE_TIMER` set.
struct Timer {
    pool: vk::QueryPool,
    period: f64,
    /// Each frame slot's timestamps were written.
    written: [bool; FRAMES_IN_FLIGHT],
    /// The times taken, in microseconds, for each pass, and the way traced (see `cycle`).
    taken: Vec<(usize, [f64; TIMER_MARKS - 1])>,
    /// `SB4_PT_CYCLE`, a list such as `0,b0,16384,0x2`: each frame in turn is traced one of these
    /// ways, with the tracing pipelines (`b`: `SB4_PT_SHADER_B`'s), the structures made to be fast to
    /// trace rather than quickly (`t`), `SB4_PT_DEBUG` value and (after an `x`) paths a pixel
    /// given, and each way's times are said apart. Timed in one run, side by side, ways that differ by a
    /// tenth of a millisecond can be told apart: from one run to the next, the same way's time
    /// changed by a millisecond on an RTX 5090.
    cycle: Vec<(bool, bool, u32, Option<u32>)>,
    /// The way each frame slot's timestamps are of, and the way of the frame being recorded.
    way: [usize; FRAMES_IN_FLIGHT],
    next: usize,
}

/// Where the timestamps are taken: the start, after the corners, the parts' structures, the
/// scene's, the surfaces that give light, the sky, the trace's three passes and the denoiser's.
const TIMER_MARKS: usize = 15;
const TIMER_NAMES: [&str; TIMER_MARKS - 1] =
    ["corners", "parts", "scene", "materials", "sky", "direct", "layer", "bounce", "temporal", "filter0", "filter1", "filter2", "filter3", "finish"];

impl Timer {
    fn new(gpu: &Gpu) -> Option<Timer> {
        std::env::var_os("SB4_TRACE_TIMER")?;
        let info = vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count((TIMER_MARKS * FRAMES_IN_FLIGHT) as u32);
        let pool = unsafe { gpu.device.create_query_pool(&info, None) }.ok()?;
        let cycle = std::env::var("SB4_PT_CYCLE")
            .ok()
            .map(|list| {
                list.split(',')
                    .filter_map(|way| {
                        let way = way.trim();
                        let (b, way) = way.strip_prefix('b').map_or((false, way), |rest| (true, rest));
                        let (slow, way) = way.strip_prefix('t').map_or((false, way), |rest| (true, rest));
                        let (debug, paths) = way.split_once('x').map_or((way, None), |(d, p)| (d, Some(p)));
                        let paths = match paths.map(str::parse) {
                            Some(Ok(p)) => Some(Some(p)),
                            Some(Err(_)) => None,
                            None => Some(None),
                        }?;
                        debug.parse().ok().map(|debug| (b, slow, debug, paths))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Timer {
            pool,
            period: f64::from(gpu.limits.timestamp_period),
            written: [false; FRAMES_IN_FLIGHT],
            taken: Vec::new(),
            cycle,
            way: [0; FRAMES_IN_FLIGHT],
            next: 0,
        })
    }

    /// How frame `frame` is traced, with `SB4_PT_CYCLE`: with the second pipelines, with structures
    /// made to be fast to trace, its debug value, and its paths a pixel where given.
    fn choose(&mut self, frame: u64) -> Option<(bool, bool, u32, Option<u32>)> {
        if self.cycle.is_empty() {
            return None;
        }
        self.next = (frame % self.cycle.len() as u64) as usize;
        Some(self.cycle[self.next])
    }

    /// Reads frame slot `f`'s times from when it was last used (done by now), and readies it.
    fn begin(&mut self, d: &ash::Device, cmd: vk::CommandBuffer, f: usize) {
        let first = (f * TIMER_MARKS) as u32;
        if std::mem::take(&mut self.written[f]) {
            let mut data = [0u64; TIMER_MARKS];
            if unsafe { d.get_query_pool_results(self.pool, first, &mut data, vk::QueryResultFlags::TYPE_64) }.is_ok() {
                self.taken.push((self.way[f], std::array::from_fn(|i| data[i + 1].wrapping_sub(data[i]) as f64 * self.period / 1e3)));
            }
            if self.taken.len() >= 240 * self.cycle.len().max(1) {
                for way in 0..self.cycle.len().max(1) {
                    let mut said = String::new();
                    for (i, name) in TIMER_NAMES.iter().enumerate() {
                        let mut v: Vec<f64> = self.taken.iter().filter(|t| t.0 == way).map(|t| t.1[i]).collect();
                        if v.is_empty() {
                            continue;
                        }
                        v.sort_by(f64::total_cmp);
                        said += &format!(" {name} {:.2}", v[v.len() / 2] / 1e3);
                    }
                    // (And the denoiser's passes together.)
                    let mut v: Vec<f64> = self.taken.iter().filter(|t| t.0 == way).map(|t| t.1[8..].iter().sum()).collect();
                    v.sort_by(f64::total_cmp);
                    if let Some(m) = v.get(v.len() / 2) {
                        said += &format!(" denoise {:.2}", m / 1e3);
                    }
                    let named = self.cycle.get(way).map_or(String::new(), |&(b, slow, debug, paths)| {
                        format!(" [{}{}{debug}{}]", if b { "b" } else { "" }, if slow { "t" } else { "" }, paths.map_or(String::new(), |p| format!("x{p}")))
                    });
                    eprintln!("[trace] card's time (ms, medians){named}:{said}");
                }
                self.taken.clear();
            }
        }
        self.way[f] = self.next;
        unsafe { d.cmd_reset_query_pool(cmd, self.pool, first, TIMER_MARKS as u32) };
    }

    fn mark(&mut self, d: &ash::Device, cmd: vk::CommandBuffer, f: usize, n: usize) {
        unsafe { d.cmd_write_timestamp2(cmd, vk::PipelineStageFlags2::ALL_COMMANDS, self.pool, (f * TIMER_MARKS + n) as u32) };
        if n == TIMER_MARKS - 1 {
            self.written[f] = true;
        }
    }
}

/// Passes of the denoiser that read their own descriptor set: the temporal one, one for each of
/// the spatial filter's steps, and the one that puts the light together, twice (as traced and
/// denoised, see [`Options::between`]).
const FILTER_STEPS: usize = 4;
const DENOISE_SETS: usize = 3 + FILTER_STEPS;

/// The pictures a pass of the denoiser reads, and those it reads and writes (denoise.wgsl's
/// bindings).
const DENOISE_READ: usize = 10;
const DENOISE_IMAGES: usize = 14;

impl Tracer {
    pub fn new(gpu: &Gpu, cache: vk::PipelineCache) -> Result<Tracer> {
        // (What was made before a step that fails is let go of: the tracer is not tried again.)
        let mut so_far = Partly::default();
        Tracer::make(gpu, cache, &mut so_far).inspect_err(|_| so_far.undo(gpu))
    }

    fn make(gpu: &Gpu, cache: vk::PipelineCache, so_far: &mut Partly) -> Result<Tracer> {
        let d = &gpu.device;
        let all = vk::ShaderStageFlags::COMPUTE;
        let binding = |n: u32, ty: vk::DescriptorType, count: u32| {
            vk::DescriptorSetLayoutBinding::default().binding(n).descriptor_type(ty).descriptor_count(count).stage_flags(all)
        };
        use vk::DescriptorType as T;
        let geometry = GEOMETRY_BUFFERS as u32 + 1;
        let bindings = [
            binding(0, T::STORAGE_BUFFER, 1),
            binding(1, T::STORAGE_BUFFER, 1),
            binding(2, T::ACCELERATION_STRUCTURE_KHR, 1),
            binding(3, T::STORAGE_BUFFER, geometry),
            binding(4, T::STORAGE_BUFFER, geometry),
            binding(5, T::SAMPLED_IMAGE, TRACED_TEXTURES),
            binding(6, T::SAMPLER, TRACED_SAMPLERS),
            binding(7, T::STORAGE_BUFFER, 1),
            binding(8, T::STORAGE_IMAGE, 1),
            binding(9, T::STORAGE_IMAGE, 1),
            binding(10, T::STORAGE_IMAGE, 1),
            binding(11, T::STORAGE_IMAGE, 1),
            binding(12, T::SAMPLED_IMAGE, 1),
            binding(13, T::SAMPLER, 1),
            binding(14, T::STORAGE_IMAGE, 1),
            binding(15, T::STORAGE_IMAGE, 1),
            binding(16, T::STORAGE_IMAGE, 1),
            binding(17, T::STORAGE_IMAGE, 1),
            binding(18, T::STORAGE_IMAGE, 1),
            binding(19, T::STORAGE_BUFFER, 1),
            binding(20, T::STORAGE_IMAGE, 1),
            binding(21, T::STORAGE_BUFFER, 1),
            binding(22, T::STORAGE_BUFFER, 1),
            binding(23, T::STORAGE_BUFFER, 1),
            binding(24, T::STORAGE_IMAGE, 1),
            binding(25, T::STORAGE_IMAGE, 1),
            binding(26, T::STORAGE_BUFFER, 1),
            binding(27, T::STORAGE_BUFFER, 1),
        ];
        debug_assert_eq!(bindings.iter().filter(|b| b.descriptor_type == T::STORAGE_BUFFER).map(|b| b.descriptor_count).sum::<u32>(), STORAGE_BUFFERS);
        let partly = vk::DescriptorBindingFlags::PARTIALLY_BOUND;
        let flags = bindings.map(|b| if b.binding == 5 || b.binding == 6 { partly } else { vk::DescriptorBindingFlags::empty() });
        let mut flags_info = vk::DescriptorSetLayoutBindingFlagsCreateInfo::default().binding_flags(&flags);
        let set_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings).push_next(&mut flags_info);
        let set_layout = unsafe { d.create_descriptor_set_layout(&set_info, None) }
            .map_err(vk_err("create descriptor set layout"))?;
        so_far.set_layouts.push(set_layout);
        let ranges = [vk::PushConstantRange::default().stage_flags(all).size(std::mem::size_of::<Constants>() as u32)];
        let set_layouts = [set_layout];
        let layout = unsafe { d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts).push_constant_ranges(&ranges), None) }
            .map_err(vk_err("create pipeline layout"))?;
        so_far.layouts.push(layout);
        let f = FRAMES_IN_FLIGHT as u32;
        let sizes = [
            vk::DescriptorPoolSize { ty: T::STORAGE_BUFFER, descriptor_count: f * STORAGE_BUFFERS },
            vk::DescriptorPoolSize { ty: T::ACCELERATION_STRUCTURE_KHR, descriptor_count: f },
            vk::DescriptorPoolSize { ty: T::SAMPLED_IMAGE, descriptor_count: f * (TRACED_TEXTURES + 1) },
            vk::DescriptorPoolSize { ty: T::SAMPLER, descriptor_count: f * (TRACED_SAMPLERS + 1) },
            vk::DescriptorPoolSize { ty: T::STORAGE_IMAGE, descriptor_count: f * 12 },
        ];
        let pool = unsafe { d.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(f).pool_sizes(&sizes), None) }
            .map_err(vk_err("create descriptor pool"))?;
        so_far.pools.push(pool);
        let layouts = [set_layout; FRAMES_IN_FLIGHT];
        let made = unsafe { d.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&layouts)) }
            .map_err(vk_err("allocate descriptor sets"))?;
        let sets: [vk::DescriptorSet; FRAMES_IN_FLIGHT] = std::array::from_fn(|i| made[i]);

        // The denoiser: pictures in and out, and the guides.
        let denoise_bindings: Vec<vk::DescriptorSetLayoutBinding> = (0..DENOISE_IMAGES)
            .map(|n| binding(n as u32, if n < DENOISE_READ { T::SAMPLED_IMAGE } else { T::STORAGE_IMAGE }, 1))
            .collect();
        let denoise_set_layout = unsafe { d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&denoise_bindings), None) }
            .map_err(vk_err("create descriptor set layout"))?;
        so_far.set_layouts.push(denoise_set_layout);
        let denoise_ranges = [vk::PushConstantRange::default().stage_flags(all).size(std::mem::size_of::<DenoiseConstants>() as u32)];
        let denoise_set_layouts = [denoise_set_layout];
        let denoise_layout = unsafe {
            d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&denoise_set_layouts).push_constant_ranges(&denoise_ranges), None)
        }
        .map_err(vk_err("create pipeline layout"))?;
        so_far.layouts.push(denoise_layout);
        let n = (FRAMES_IN_FLIGHT * DENOISE_SETS) as u32;
        let denoise_sizes = [
            vk::DescriptorPoolSize { ty: T::SAMPLED_IMAGE, descriptor_count: n * DENOISE_READ as u32 },
            vk::DescriptorPoolSize { ty: T::STORAGE_IMAGE, descriptor_count: n * (DENOISE_IMAGES - DENOISE_READ) as u32 },
        ];
        let denoise_pool = unsafe { d.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(n).pool_sizes(&denoise_sizes), None) }
            .map_err(vk_err("create descriptor pool"))?;
        so_far.pools.push(denoise_pool);
        let denoise_layouts = vec![denoise_set_layout; n as usize];
        let made = unsafe { d.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(denoise_pool).set_layouts(&denoise_layouts)) }
            .map_err(vk_err("allocate descriptor sets"))?;
        let denoise_sets = std::array::from_fn(|f| std::array::from_fn(|p| made[f * DENOISE_SETS + p]));

        let sampler = unsafe {
            d.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .max_lod(0.0),
                None,
            )
        }
        .map_err(vk_err("create sampler"))?;
        so_far.sampler = Some(sampler);
        let stand_in = Buffer::new(gpu, 256, vk::BufferUsageFlags::STORAGE_BUFFER)?;
        so_far.buffers.push(Buffer { ..stand_in });
        let openness = Buffer::new(gpu, 32, vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST)?;
        so_far.buffers.push(Buffer { ..openness });
        // (Last: nothing after it can fail and leave the thread with the device.)
        let device = d.clone();
        let info = gpu.shader_info.clone();
        let with_guides = gpu.nvidia;
        let compiling = std::thread::Builder::new()
            .name("path tracing pipelines".into())
            .spawn(move || compile(&device, cache, layout, denoise_layout, info, with_guides))
            .map_err(|e| format!("path tracing: start compiling: {e}"))?;
        let warming = gpu.ray_tracing.as_ref().and_then(|rt| {
            let (device, accel, memory, family, align, integrated) = (d.clone(), rt.accel.clone(), gpu.memory, gpu.queue_family, rt.scratch_align, gpu.integrated);
            std::thread::Builder::new()
                .name("path tracing builds".into())
                .spawn(move || {
                    if let Err(e) = warm_up(&device, &accel, &memory, family, align, integrated) {
                        eprintln!("[render] {e}");
                    }
                })
                .ok()
        });
        Ok(Tracer {
            set_layout,
            layout,
            pool,
            sets,
            scene_pipeline: vk::Pipeline::null(),
            material_pipelines: [vk::Pipeline::null(); 2],
            sky_pipeline: vk::Pipeline::null(),
            trace_pipelines: [vk::Pipeline::null(); 5],
            trace_pipelines_b: [vk::Pipeline::null(); 5],
            guides_pipeline: vk::Pipeline::null(),
            with_guides: gpu.nvidia,
            denoise_set_layout,
            denoise_layout,
            denoise_pool,
            denoise_sets,
            temporal_pipeline: vk::Pipeline::null(),
            filter_pipeline: vk::Pipeline::null(),
            finish_pipeline: vk::Pipeline::null(),
            compiling: Some(compiling),
            warming,
            sampler,
            records: Default::default(),
            instances: Default::default(),
            corners: None,
            made: None,
            emits: None,
            gathered: None,
            scratch: None,
            blas: Default::default(),
            tlas: None,
            sky: None,
            targets: None,
            guides: None,
            rows_changed: None,
            rows_all: false,
            fresh: Vec::new(),
            garbage: Vec::new(),
            frame: 0,
            last: false,
            went_on: false,
            shown: false,
            between: false,
            jitter_before: [0.0; 2],
            stand_in,
            openness,
            emits_said: None,
            layer_said: None,
            openness_fresh: true,
            timer: Timer::new(gpu),
            sized: Default::default(),
        })
    }

    /// Whether the pipelines are compiled (and the tracer can [`record`](Self::record)), taking
    /// them from their thread when they are.
    pub fn ready(&mut self) -> Result<bool> {
        if self.compiling.as_ref().is_some_and(|c| c.is_finished()) {
            self.finish_compiling()?;
        }
        Ok(self.compiling.is_none())
    }

    /// Waits for the pipelines still being compiled, so that they are in the cache that is saved
    /// as the program ends. (Letting go of the tracer would wait for them in any case.)
    pub fn wait_compiled(&mut self) {
        if let Err(e) = self.finish_compiling() {
            eprintln!("[render] {e}");
        }
    }

    fn finish_compiling(&mut self) -> Result<()> {
        let Some(compiling) = self.compiling.take() else { return Ok(()) };
        let made = compiling.join().map_err(|_| "path tracing: compiling stopped".to_string())??;
        [self.scene_pipeline, self.sky_pipeline, self.temporal_pipeline, self.filter_pipeline, self.finish_pipeline] =
            [made[0], made[1], made[4], made[5], made[6]];
        self.trace_pipelines = [made[2], made[3], made[7], made[10], made[11]];
        self.material_pipelines = [made[8], made[9]];
        let more = 12 + usize::from(self.with_guides);
        if self.with_guides {
            self.guides_pipeline = made[12];
        }
        if made.len() > more + 4 {
            self.trace_pipelines_b = [made[more], made[more + 1], made[more + 2], made[more + 3], made[more + 4]];
        }
        Ok(())
    }

    /// The pictures of the light, diffuse and specular, and of the light of what is seen through,
    /// the raster pass reads (in the general layout), once a frame has been traced.
    pub fn light_views(&self) -> Option<LightViews> {
        let targets = self.targets.as_ref().filter(|_| self.shown)?;
        let [diffuse, specular] = targets.shown.each_ref().map(|i| i.view);
        Some(LightViews { diffuse, specular, see_through: targets.see_through.view })
    }

    /// The pictures of the light for one drawn by the last light traced and not traced itself:
    /// those of [`Tracer::light_views`], denoised where they are not (see [`Options::between`]).
    pub fn between_views(&self) -> Option<LightViews> {
        let views = self.light_views()?;
        let targets = self.targets.as_ref().filter(|_| self.between)?;
        let [diffuse, specular] = targets.between.as_ref()?.each_ref().map(|i| i.view);
        Some(LightViews { diffuse, specular, ..views })
    }

    /// The size of the pictures of the light, if any have been made.
    pub fn extent(&self) -> Option<vk::Extent2D> {
        self.targets.as_ref().map(|t| t.extent)
    }

    /// What DLSS Ray Reconstruction denoises the frame's light by (written where
    /// [`Options::guides`]), in `GENERAL`, ready to be read by compute shaders: albedo,
    /// specular albedo, normal and roughness.
    pub fn guides(&self) -> Option<[crate::upscale::Guide; 3]> {
        let (_, guides) = self.guides.as_ref()?;
        Some(guides.each_ref().map(crate::upscale::Guide::of))
    }

    /// Which of the two denoised pictures is this frame's.
    fn this(&self) -> usize {
        (self.frame & 1) as usize
    }

    /// Forgets the light of frames before (a cut: a new scene, the camera somewhere else).
    pub fn forget(&mut self) {
        (self.last, self.went_on) = (false, false);
    }

    /// For a frame not traced (no 3D scene, or the pipelines still compiling) while DLSS Ray
    /// Reconstruction denoises: records into `cmd` guides that change nothing (albedo white, no
    /// specular, a normal facing the camera) for a render target of `extent`, so that it goes on
    /// rather than DLSS being readied again for each such frame.
    pub fn neutral_guides(&mut self, gpu: &Gpu, alloc: &mut Allocator, cmd: vk::CommandBuffer, extent: vk::Extent2D) -> Result<()> {
        // (The guides alone: the other pictures are made when a scene is traced.)
        self.make_guides(gpu, alloc, extent)?;
        let d = &gpu.device;
        let color = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
        // As in `record`: what the frames before did with them done first, new ones to `GENERAL`.
        let before = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE);
        let fresh: Vec<vk::ImageMemoryBarrier2> = self
            .fresh
            .drain(..)
            .map(|image| {
                vk::ImageMemoryBarrier2::default()
                    .image(image)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    // (After all before it: a picture new to the tracer may have been given
                    // to DLSS already, which changes its layout as it reads it.)
                    .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                    .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER | vk::PipelineStageFlags2::COMPUTE_SHADER | vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE | vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE)
                    .subresource_range(color)
            })
            .collect();
        let Some((_, guides)) = &self.guides else { return Ok(()) };
        let values = NEUTRAL_GUIDES;
        let after = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE);
        unsafe {
            d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[before]).image_memory_barriers(&fresh));
            for (image, value) in guides.iter().zip(values) {
                let clear = vk::ClearColorValue { float32: value };
                d.cmd_clear_color_image(cmd, image.image, vk::ImageLayout::GENERAL, &clear, &[color]);
            }
            d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[after]));
        }
        Ok(())
    }

    fn throw(&mut self, g: Garbage) {
        self.garbage.push((self.frame, g));
    }

    fn collect(&mut self, gpu: &Gpu, alloc: &mut Allocator, all: bool) {
        let frame = self.frame;
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.garbage).into_iter().partition(|(at, _)| all || at + FRAMES_IN_FLIGHT as u64 + 1 <= frame);
        self.garbage = kept;
        for (_, g) in gone {
            match g {
                Garbage::Buffer(b) => b.destroy(gpu),
                Garbage::Accel(a) => a.destroy(gpu),
                Garbage::Image(i) => gpu.destroy_image(alloc, &i),
            }
        }
    }

    fn image(&mut self, gpu: &Gpu, alloc: &mut Allocator, extent: vk::Extent2D) -> Result<Image> {
        let image = gpu.create_image(
            alloc,
            vk::Format::R16G16B16A16_SFLOAT,
            extent,
            1,
            // (Cleared too: see `neutral_guides`.)
            vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        )?;
        self.fresh.push(image.image);
        Ok(image)
    }

    /// The pictures for a render target of `extent`, `rows` of whose rows the camera draws on,
    /// with the light from around traced for one pixel in `rate` by `rate`: made, where those
    /// there are for another size. (Those of the game's own denoiser and for the pictures between
    /// are made when they are first wanted: [`Tracer::make_history`].)
    fn make_targets(&mut self, gpu: &Gpu, alloc: &mut Allocator, extent: vk::Extent2D, rows: u32, rate: u32) -> Result<()> {
        // (Rows that change from one picture to the next, as cameras take turns: all of them,
        // from then on.)
        let mut rows = if self.rows_all { extent.height.max(1) } else { rows };
        if let Some(t) = &self.targets {
            if (t.extent, t.rows, t.rate) == (extent, rows, rate) {
                return Ok(());
            }
            if t.extent == extent && t.rows != rows && !self.rows_all {
                if self.rows_changed.is_some_and(|at| self.frame < at + 120) {
                    self.rows_all = true;
                    rows = extent.height.max(1);
                    if (t.rows, t.rate) == (rows, rate) {
                        return Ok(());
                    }
                }
                self.rows_changed = Some(self.frame);
            }
        }
        self.throw_targets();
        // (Guides for a render target of another size are of no use either.)
        if self.guides.as_ref().is_some_and(|(of, _)| *of != extent)
            && let Some((_, old)) = self.guides.take()
        {
            for image in old {
                self.throw(Garbage::Image(image));
            }
        }
        (self.last, self.shown, self.between) = (false, false, false);
        let size = vk::Extent2D { width: extent.width.max(1), height: rows.max(1) };
        let rate = rate.max(1);
        let traced = vk::Extent2D { width: size.width.div_ceil(rate), height: size.height.div_ceil(rate) };
        // (Beside it what those surfaces reflect, where the card has pictures that wide: the raster
        // pass takes no reflection from one that is not.)
        let wide = vk::Extent2D { width: if size.width * 2 > gpu.limits.max_image_dimension2_d { size.width } else { size.width * 2 }, ..size };
        let [direct, around, specular, see_through, shade, highlight, guide0, guide1, motion, shown0, shown1] =
            self.images(gpu, alloc, [size, traced, traced, wide, size, size, size, size, size, size, size])?;
        // (What each pixel met, then the layer seen through's list: see `layer_work_at`.)
        let (layer_at, layer_bytes) = layer_work_at(size.width, size.height);
        // (Copied from by the development aid `SB4_PT_LAYER`.)
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::INDIRECT_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC;
        let met = match Buffer::new(gpu, layer_at + layer_bytes, usage) {
            Ok(met) => met,
            Err(e) => {
                for image in [direct, around, specular, see_through, shade, highlight, guide0, guide1, motion, shown0, shown1] {
                    self.fresh.retain(|&f| f != image.image);
                    self.throw(Garbage::Image(image));
                }
                return Err(e);
            }
        };
        self.targets = Some(Targets {
            extent,
            rows,
            rate,
            direct,
            around,
            specular,
            see_through,
            shade,
            highlight,
            met,
            guide: [guide0, guide1],
            motion,
            shown: [shown0, shown1],
            history: None,
            between: None,
        });
        Ok(())
    }

    /// Pictures of these sizes, all of them or none: where one cannot be made (no room on the
    /// card), those made before it are let go of.
    fn images<const N: usize>(&mut self, gpu: &Gpu, alloc: &mut Allocator, sizes: [vk::Extent2D; N]) -> Result<[Image; N]> {
        let mut made: Vec<Image> = Vec::with_capacity(N);
        for size in sizes {
            match self.image(gpu, alloc, size) {
                Ok(image) => made.push(image),
                Err(e) => {
                    for image in made {
                        self.fresh.retain(|&f| f != image.image);
                        self.throw(Garbage::Image(image));
                    }
                    return Err(e);
                }
            }
        }
        made.try_into().map_err(|_| "path tracing: pictures miscounted".to_string())
    }

    /// The game's own denoiser's pictures, and those for the pictures between where `between`:
    /// made, where the pictures there are have none yet.
    fn make_history(&mut self, gpu: &Gpu, alloc: &mut Allocator, between: bool) -> Result<()> {
        let Some(t) = &self.targets else { return Ok(()) };
        let size = vk::Extent2D { width: t.extent.width.max(1), height: t.rows.max(1) };
        let (has_history, has_between) = (t.history.is_some(), t.between.is_some());
        if !has_history {
            let [l0, l1, l2, l3, s0, s1, m0, m1, f0, f1, f2, f3] = self.images(gpu, alloc, [size; 12])?;
            let history = History { light: [[l0, l1], [l2, l3]], lights: [s0, s1], moments: [m0, m1], filter: [[f0, f1], [f2, f3]] };
            // (It holds nothing of the frames before.)
            self.last = false;
            if let Some(t) = &mut self.targets {
                t.history = Some(history);
            }
        }
        if between && !has_between {
            let pictures = self.images(gpu, alloc, [size; 2])?;
            if let Some(t) = &mut self.targets {
                t.between = Some(pictures);
            }
        }
        Ok(())
    }

    /// The guides DLSS Ray Reconstruction denoises by, for a render target of `extent`: made,
    /// where those there are for another size (`true`: new ones, which hold nothing yet).
    fn make_guides(&mut self, gpu: &Gpu, alloc: &mut Allocator, extent: vk::Extent2D) -> Result<bool> {
        if self.guides.as_ref().is_some_and(|(of, _)| *of == extent) {
            return Ok(false);
        }
        if let Some((_, old)) = self.guides.take() {
            for image in old {
                self.throw(Garbage::Image(image));
            }
        }
        let guides = self.images(gpu, alloc, [extent; 3])?;
        self.guides = Some((extent, guides));
        Ok(true)
    }

    /// The pictures (not the guides) go to what is let go of once the frames that may still use
    /// them are done.
    fn throw_targets(&mut self) {
        let Some(old) = self.targets.take() else { return };
        let Targets { extent: _, rows: _, rate: _, direct, around, specular, see_through, shade, highlight, met, guide, motion, shown, history, between } = old;
        let mut all: Vec<Image> = [direct, around, specular, see_through, shade, highlight, motion].into_iter().chain(guide).chain(shown).collect();
        if let Some(History { light, lights, moments, filter }) = history {
            all.extend(light.into_iter().flatten().chain(lights).chain(moments).chain(filter.into_iter().flatten()));
        }
        all.extend(between.into_iter().flatten());
        for image in all {
            self.throw(Garbage::Image(image));
        }
        self.throw(Garbage::Buffer(met));
    }

    /// Lets go of all that is as large as the picture or the scene (the pictures, the guides, the
    /// scene's buffers and structures), at once: for when the graphics card is done with every
    /// frame (the render target is being made again at another size), or nothing has been traced
    /// for some frames (path tracing turned off: at 5120 by 2160 the pictures alone were 3 GiB
    /// kept for nothing). The pipelines stay: tracing again starts with the next picture.
    pub fn release(&mut self, gpu: &Gpu, alloc: &mut Allocator) {
        self.throw_targets();
        if let Some((_, guides)) = self.guides.take() {
            for image in guides {
                self.throw(Garbage::Image(image));
            }
        }
        for b in [self.corners.take(), self.made.take(), self.emits.take(), self.gathered.take(), self.scratch.take()].into_iter().flatten() {
            self.throw(Garbage::Buffer(b));
        }
        let structures: Vec<Accel> = self.blas.iter_mut().filter_map(Option::take).chain(self.tlas.take()).collect();
        for a in structures {
            self.throw(Garbage::Accel(a));
        }
        // (The sky's picture too, small as it is: none is left that has yet to be laid out.)
        if let Some(sky) = self.sky.take() {
            self.throw(Garbage::Image(sky));
        }
        self.fresh.clear();
        (self.last, self.went_on, self.shown, self.between) = (false, false, false, false);
        // (Whether the cameras take turns on other rows is found again by the next pictures.)
        (self.rows_all, self.rows_changed) = (false, None);
        self.collect(gpu, alloc, true);
    }

    /// Whether there is anything [`Tracer::release`] would let go of.
    pub fn holds(&self) -> bool {
        self.targets.is_some() || self.guides.is_some() || self.corners.is_some() || !self.garbage.is_empty()
    }

    /// `buffer` with room for `size` bytes (a new one, half as large again as asked, where it has
    /// not: twice as large and then up to the next power of two, the scene's buffers were two to
    /// four times what they held).
    fn room(&mut self, gpu: &Gpu, which: fn(&mut Self) -> &mut Option<Buffer>, size: u64, usage: vk::BufferUsageFlags) -> Result<()> {
        if which(self).as_ref().is_some_and(|b| b.size >= size) {
            return Ok(());
        }
        let made = Buffer::new(gpu, (size + size / 2).next_multiple_of(1 << 16).max(1 << 16), usage)?;
        if let Some(old) = which(self).replace(made) {
            self.throw(Garbage::Buffer(old));
        }
        Ok(())
    }

    /// Records the frame's tracing into `cmd` (frame in flight `f`), before its raster pass: the
    /// light in the pictures [`Tracer::light_views`] gives, for a render target of `extent`.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        gpu: &Gpu,
        alloc: &mut Allocator,
        cmd: vk::CommandBuffer,
        f: usize,
        scene: &Scene,
        extent: vk::Extent2D,
        options: Options,
    ) -> Result<()> {
        let Some(rt) = gpu.ray_tracing.as_ref() else {
            return Err("path tracing: no ray tracing".into());
        };
        self.frame += 1;
        self.collect(gpu, alloc, false);
        let d = &gpu.device;
        // The pictures: of the rows the scene's camera draws on, and those the way the light is
        // denoised uses.
        self.make_targets(gpu, alloc, extent, rows_of(scene.view, extent), options.rate)?;
        let rows = self.targets.as_ref().map_or(extent.height, |t| t.rows);
        let between = options.between && !options.denoise;
        if options.denoise || between {
            self.make_history(gpu, alloc, between)?;
        }
        // (Nothing reads the guides once Ray Reconstruction is off.)
        if !options.guides && let Some((_, old)) = self.guides.take() {
            for image in old {
                self.throw(Garbage::Image(image));
            }
        }
        let new_guides = options.guides && self.make_guides(gpu, alloc, extent)?;
        if self.sky.is_none() {
            let sky = self.image(gpu, alloc, vk::Extent2D { width: SKY_SIZE, height: SKY_SIZE })?;
            self.sky = Some(sky);
        }

        // The records, and the instances of the three parts' structures.
        let records: &[u8] = unsafe { std::slice::from_raw_parts(scene.records.as_ptr().cast(), std::mem::size_of_val(&scene.records[..])) };
        let records_size = (records.len() as u64).max(256);
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER;
        match &mut self.records[f] {
            Some(b) => {
                gpu.ensure_host_buffer(b, records_size, usage)?;
            }
            slot => *slot = Some(gpu.create_host_buffer(records_size.next_power_of_two().max(1 << 16), usage)?),
        }
        self.records[f].as_mut().ok_or("no records buffer")?.write(0, records);
        if self.instances[f].is_none() {
            let usage = vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
            self.instances[f] = Some(Buffer::new(gpu, (PARTS * std::mem::size_of::<vk::AccelerationStructureInstanceKHR>()) as u64, usage)?);
        }
        let corners: u32 = scene.records.iter().map(|r| r.corners).sum();
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
        self.room(gpu, |t| &mut t.corners, u64::from(corners.max(3)) * 12, usage)?;
        let corners_address = self.corners.as_ref().map_or(0, |b| b.address);
        let made: u64 = scene.records.iter().map(|r| u64::from(r.corners) * u64::from(r.made_words)).sum();
        self.room(gpu, |t| &mut t.made, made.max(1) * 4, vk::BufferUsageFlags::STORAGE_BUFFER)?;
        let emits_before = self.emits.as_ref().map(|b| b.buffer);
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST;
        self.room(gpu, |t| &mut t.emits, (scene.records.len() as u64).max(1) * EMITS_SIZE, usage)?;
        // (A new one holds whatever was in its memory, and not every place in it is written each
        // picture: the glows' are written only where one lies on a surface that gives light.)
        if let Some(emits) = self.emits.as_ref().filter(|b| Some(b.buffer) != emits_before) {
            unsafe { gpu.device.cmd_fill_buffer(cmd, emits.buffer, 0, vk::WHOLE_SIZE, 0) };
        }
        // What `cs_material`'s threads add up for each draw (pathtrace.wgsl's `gathered`), and
        // after that the list of those that give light of their own (how many, then a word each),
        // emptied for each picture.
        let draws = scene.records.len() as u64;
        self.room(gpu, |t| &mut t.gathered, draws.max(1) * EMITS_SIZE + (draws + 1) * 4, vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST)?;
        if let Some(gathered) = &self.gathered {
            // (After what the picture before did with it, on the card.)
            let free = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE);
            unsafe { gpu.device.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[free])) };
            let filled = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE);
            unsafe {
                gpu.device.cmd_fill_buffer(cmd, gathered.buffer, 0, vk::WHOLE_SIZE, 0);
                gpu.device.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[filled]));
            }
        }
        self.say_emits(gpu);
        self.say_layer(gpu);

        // The parts' geometries: one a draw, its own triangles.
        // (Each list as long as it will be from the start.)
        let mut geometries: [Vec<vk::AccelerationStructureGeometryKHR>; PARTS] = std::array::from_fn(|p| Vec::with_capacity(scene.parts[p] as usize));
        let mut ranges: [Vec<vk::AccelerationStructureBuildRangeInfoKHR>; PARTS] = std::array::from_fn(|p| Vec::with_capacity(scene.parts[p] as usize));
        let mut counts: [Vec<u32>; PARTS] = std::array::from_fn(|p| Vec::with_capacity(scene.parts[p] as usize));
        let mut shapes: [Vec<(u32, u32)>; PARTS] = std::array::from_fn(|p| Vec::with_capacity(scene.parts[p] as usize));
        let mut first = 0usize;
        for part in 0..PARTS {
            let n = scene.parts[part] as usize;
            for r in &scene.records[first..first + n] {
                let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
                    .vertex_format(vk::Format::R32G32B32_SFLOAT)
                    .vertex_data(vk::DeviceOrHostAddressConstKHR { device_address: corners_address + u64::from(r.first_corner) * 12 })
                    .vertex_stride(12)
                    .max_vertex(r.corners.max(1) - 1)
                    .index_type(vk::IndexType::NONE_KHR);
                // (Mario in the air: see `PLAYER`.)
                let player = r.flags & PLAYER != 0 && scene.player_air > 0;
                let flags = if r.flags & (ALPHA_TESTED | SEEN_THROUGH) != 0 || part == GLOWS || player {
                    vk::GeometryFlagsKHR::NO_DUPLICATE_ANY_HIT_INVOCATION
                } else {
                    vk::GeometryFlagsKHR::OPAQUE
                };
                geometries[part].push(
                    vk::AccelerationStructureGeometryKHR::default()
                        .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
                        .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
                        .flags(flags),
                );
                ranges[part].push(vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(r.corners / 3));
                counts[part].push(r.corners / 3);
                shapes[part].push((r.corners, flags.as_raw()));
            }
            first += n;
        }
        // (Development aid, `SB4_PT_CYCLE`: each frame in turn traced another way, see `Timer`.)
        let mut options = options;
        let mut pipelines = self.trace_pipelines;
        // (Made quickly: on a Radeon RX 7900 XT, structures made to be fast to trace took 0.76 ms more
        // to make and 0.44 less to trace. On a chip with the processor's memory, tracing is the
        // slower part, and for a scene of some tens of thousands of triangles they saved about
        // twice what they cost: not with many more, which take as much longer to make, and no
        // pixel more to trace.)
        let fast_to_trace = gpu.integrated && corners < FAST_TO_TRACE;
        let mut build_flags = if fast_to_trace {
            vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE
        } else {
            vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_BUILD
        };
        if let Some((b, slow, debug, paths)) = self.timer.as_mut().and_then(|t| t.choose(self.frame)) {
            options.debug = debug;
            options.paths = paths.unwrap_or(options.paths);
            if b && self.trace_pipelines_b[0] != vk::Pipeline::null() {
                pipelines = self.trace_pipelines_b;
            }
            if slow {
                // (The other of the two.)
                build_flags = if fast_to_trace {
                    vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_BUILD
                } else {
                    vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE
                };
            }
        }
        let mut scratch_at = [0u64; PARTS + 1];
        let mut scratch_size = 0u64;
        let align = rt.scratch_align;
        for part in 0..PARTS {
            if geometries[part].is_empty() {
                continue;
            }
            let info = vk::AccelerationStructureBuildGeometryInfoKHR::default()
                .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
                .flags(build_flags)
                .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                .geometries(&geometries[part]);
            let (size, build_scratch) = Sized::of(&mut self.sized[part], build_flags, std::mem::take(&mut shapes[part]), || {
                let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
                unsafe { rt.accel.get_acceleration_structure_build_sizes(vk::AccelerationStructureBuildTypeKHR::DEVICE, &info, &counts[part], &mut sizes) };
                sizes
            });
            if self.blas[part].as_ref().is_none_or(|a| a.buffer.size < size) {
                let made = Accel::new(gpu, (size * 3 / 2).next_multiple_of(256), vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)?;
                if let Some(old) = self.blas[part].replace(made) {
                    self.throw(Garbage::Accel(old));
                }
            }
            scratch_at[part] = scratch_size;
            scratch_size = (scratch_size + build_scratch).next_multiple_of(align);
        }
        // The instances: each part's structure once, where it is (eye space).
        let identity = vk::TransformMatrixKHR { matrix: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0] };
        let mut instances = Vec::new();
        let mut first_record = 0u32;
        for part in 0..PARTS {
            if !geometries[part].is_empty() {
                let (mask, flags) = match part {
                    ONE_SIDED => (1, vk::GeometryInstanceFlagsKHR::empty()),
                    TWO_SIDED => (1, vk::GeometryInstanceFlagsKHR::TRIANGLE_FACING_CULL_DISABLE),
                    SKY => (4, vk::GeometryInstanceFlagsKHR::TRIANGLE_FACING_CULL_DISABLE),
                    SEE_THROUGH => (8, vk::GeometryInstanceFlagsKHR::TRIANGLE_FACING_CULL_DISABLE),
                    CUT_OFF => (32, vk::GeometryInstanceFlagsKHR::TRIANGLE_FACING_CULL_DISABLE),
                    _ => (16, vk::GeometryInstanceFlagsKHR::TRIANGLE_FACING_CULL_DISABLE),
                };
                instances.push(vk::AccelerationStructureInstanceKHR {
                    transform: identity,
                    instance_custom_index_and_mask: vk::Packed24_8::new(first_record, mask),
                    instance_shader_binding_table_record_offset_and_flags: vk::Packed24_8::new(0, flags.as_raw() as u8),
                    acceleration_structure_reference: vk::AccelerationStructureReferenceKHR {
                        device_handle: self.blas[part].as_ref().map_or(0, |a| a.address),
                    },
                });
            }
            first_record += scene.parts[part];
        }
        let instance_bytes: &[u8] = unsafe { std::slice::from_raw_parts(instances.as_ptr().cast(), std::mem::size_of_val(&instances[..])) };
        let instance_buffer = self.instances[f].as_ref().ok_or("no instance buffer")?;
        let instance_address = instance_buffer.address;
        if !instance_bytes.is_empty() {
            // (Before the barrier below, which has the builds wait for it.)
            unsafe { d.cmd_update_buffer(cmd, instance_buffer.buffer, 0, instance_bytes) };
        }
        if std::mem::take(&mut self.openness_fresh) {
            unsafe { d.cmd_fill_buffer(cmd, self.openness.buffer, 0, vk::WHOLE_SIZE, 0) };
        }
        let tlas_geometry = [vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::INSTANCES)
            .geometry(vk::AccelerationStructureGeometryDataKHR {
                instances: vk::AccelerationStructureGeometryInstancesDataKHR::default()
                    .data(vk::DeviceOrHostAddressConstKHR { device_address: instance_address }),
            })];
        let tlas_info = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(vk::AccelerationStructureTypeKHR::TOP_LEVEL)
            .flags(build_flags)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .geometries(&tlas_geometry);
        let (tlas_size, tlas_scratch) = Sized::of(&mut self.sized[PARTS], build_flags, Vec::new(), || {
            let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
            unsafe { rt.accel.get_acceleration_structure_build_sizes(vk::AccelerationStructureBuildTypeKHR::DEVICE, &tlas_info, &[PARTS as u32], &mut sizes) };
            sizes
        });
        if self.tlas.as_ref().is_none_or(|a| a.buffer.size < tlas_size) {
            let made = Accel::new(gpu, tlas_size.next_multiple_of(256), vk::AccelerationStructureTypeKHR::TOP_LEVEL)?;
            if let Some(old) = self.tlas.replace(made) {
                self.throw(Garbage::Accel(old));
            }
        }
        scratch_at[PARTS] = scratch_size;
        scratch_size += tlas_scratch;
        self.room(gpu, |t| &mut t.scratch, scratch_size + align, vk::BufferUsageFlags::STORAGE_BUFFER)?;
        let scratch_address = self.scratch.as_ref().map_or(0, |b| b.address.next_multiple_of(align));

        // The descriptors.
        let targets = self.targets.as_ref().ok_or("no targets")?;
        let sky = self.sky.as_ref().ok_or("no sky")?;
        let set = self.sets[f];
        let buffer = |b: vk::Buffer| [vk::DescriptorBufferInfo { buffer: b, offset: 0, range: vk::WHOLE_SIZE }];
        let consts_info = buffer(scene.consts);
        let records_info = buffer(self.records[f].as_ref().map_or(vk::Buffer::null(), |b| b.buffer));
        let corners_info = buffer(self.corners.as_ref().map_or(vk::Buffer::null(), |b| b.buffer));
        let made_info = buffer(self.made.as_ref().map_or(vk::Buffer::null(), |b| b.buffer));
        let emits_info = buffer(self.emits.as_ref().map_or(vk::Buffer::null(), |b| b.buffer));
        let gathered_info = buffer(self.gathered.as_ref().map_or(vk::Buffer::null(), |b| b.buffer));
        // (A buffer there is none of, the frame's own among them before a frame has any, is
        // never read: a stand-in fills its place.)
        let stand_in = self.stand_in.buffer;
        let geometry_info = |index: bool| -> Vec<vk::DescriptorBufferInfo> {
            scene
                .geometry
                .iter()
                .map(|&(v, i)| if index { i } else { v })
                .chain([if index { scene.frame_geometry.1 } else { scene.frame_geometry.0 }])
                .map(|b| {
                    let b = if b == vk::Buffer::null() { stand_in } else { b };
                    vk::DescriptorBufferInfo { buffer: b, offset: 0, range: vk::WHOLE_SIZE }
                })
                .collect()
        };
        let vertex_info = geometry_info(false);
        let index_info = geometry_info(true);
        let textures: Vec<vk::DescriptorImageInfo> = scene
            .views
            .iter()
            .take(TRACED_TEXTURES as usize)
            .map(|&v| vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: v, image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL })
            .collect();
        let samplers: Vec<vk::DescriptorImageInfo> = scene
            .samplers
            .iter()
            .take(TRACED_SAMPLERS as usize)
            .map(|&s| vk::DescriptorImageInfo { sampler: s, image_view: vk::ImageView::null(), image_layout: vk::ImageLayout::UNDEFINED })
            .collect();
        let storage = |i: &Image| [vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: i.view, image_layout: vk::ImageLayout::GENERAL }];
        let direct_info = storage(&targets.direct);
        let around_info = storage(&targets.around);
        let met_buffer = targets.met.buffer;
        let met_info = buffer(met_buffer);
        let (layer_at, layer_bytes) = layer_work_at(targets.extent.width.max(1), targets.rows.max(1));
        let layer_info = [vk::DescriptorBufferInfo { buffer: targets.met.buffer, offset: layer_at, range: layer_bytes }];
        let openness_info = buffer(self.openness.buffer);
        let specular_info = storage(&targets.specular);
        let see_through_info = storage(&targets.see_through);
        let shade_info = storage(&targets.shade);
        let highlight_info = storage(&targets.highlight);
        let guide_info = storage(&targets.guide[self.this()]);
        let motion_info = storage(&targets.motion);
        // (Where no guides are written, their places hold a picture that is there.)
        let guides = self.guides.as_ref().map(|(_, guides)| guides);
        let [albedo_info, specular_albedo_info, normal_roughness_info] = [0, 1, 2].map(|i| storage(guides.map_or(&targets.direct, |g| &g[i])));
        let sky_info = storage(sky);
        let sky_sampler = [vk::DescriptorImageInfo { sampler: self.sampler, image_view: vk::ImageView::null(), image_layout: vk::ImageLayout::UNDEFINED }];
        let tlas_handles = [self.tlas.as_ref().map_or(vk::AccelerationStructureKHR::null(), |a| a.handle)];
        let mut tlas_write = vk::WriteDescriptorSetAccelerationStructureKHR::default().acceleration_structures(&tlas_handles);
        use vk::DescriptorType as T;
        let write = |n: u32, ty: T| vk::WriteDescriptorSet::default().dst_set(set).dst_binding(n).descriptor_type(ty);
        let mut writes = vec![
            write(0, T::STORAGE_BUFFER).buffer_info(&consts_info),
            write(1, T::STORAGE_BUFFER).buffer_info(&records_info),
            write(3, T::STORAGE_BUFFER).buffer_info(&vertex_info),
            write(4, T::STORAGE_BUFFER).buffer_info(&index_info),
            write(7, T::STORAGE_BUFFER).buffer_info(&corners_info),
            write(8, T::STORAGE_IMAGE).image_info(&direct_info),
            write(9, T::STORAGE_IMAGE).image_info(&specular_info),
            write(10, T::STORAGE_IMAGE).image_info(&guide_info),
            write(11, T::STORAGE_IMAGE).image_info(&sky_info),
            write(12, T::SAMPLED_IMAGE).image_info(&sky_info),
            write(13, T::SAMPLER).image_info(&sky_sampler),
            write(14, T::STORAGE_IMAGE).image_info(&motion_info),
            write(15, T::STORAGE_IMAGE).image_info(&albedo_info),
            write(16, T::STORAGE_IMAGE).image_info(&specular_albedo_info),
            write(17, T::STORAGE_IMAGE).image_info(&normal_roughness_info),
            write(18, T::STORAGE_IMAGE).image_info(&see_through_info),
            write(19, T::STORAGE_BUFFER).buffer_info(&made_info),
            write(20, T::STORAGE_IMAGE).image_info(&around_info),
            write(21, T::STORAGE_BUFFER).buffer_info(&met_info),
            write(22, T::STORAGE_BUFFER).buffer_info(&openness_info),
            write(23, T::STORAGE_BUFFER).buffer_info(&emits_info),
            write(24, T::STORAGE_IMAGE).image_info(&shade_info),
            write(25, T::STORAGE_IMAGE).image_info(&highlight_info),
            write(26, T::STORAGE_BUFFER).buffer_info(&gathered_info),
            write(27, T::STORAGE_BUFFER).buffer_info(&layer_info),
        ];
        let mut tlas_desc = write(2, T::ACCELERATION_STRUCTURE_KHR).push_next(&mut tlas_write);
        tlas_desc.descriptor_count = 1;
        writes.push(tlas_desc);
        if !textures.is_empty() {
            writes.push(write(5, T::SAMPLED_IMAGE).image_info(&textures));
        }
        if !samplers.is_empty() {
            writes.push(write(6, T::SAMPLER).image_info(&samplers));
        }
        unsafe { d.update_descriptor_sets(&writes, &[]) };

        // What the frames before did with the buffers and pictures is done before they are
        // written again; new pictures go to the general layout, where they stay.
        // (The clears of new pictures below too: DLSS changes the guides' layouts as it reads them.)
        let everything = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER | vk::PipelineStageFlags2::ACCELERATION_STRUCTURE_BUILD_KHR | vk::PipelineStageFlags2::ALL_TRANSFER)
            .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
        let whole = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
        let new: Vec<vk::Image> = std::mem::take(&mut self.fresh);
        let fresh: Vec<vk::ImageMemoryBarrier2> = new
            .iter()
            .map(|&image| {
                vk::ImageMemoryBarrier2::default()
                    .image(image)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    // (After all before it: a picture new to the tracer may have been given
                    // to DLSS already, which changes its layout as it reads it.)
                    .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                    .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER | vk::PipelineStageFlags2::COMPUTE_SHADER | vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE | vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE)
                    .subresource_range(whole)
            })
            .collect();
        unsafe {
            d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[everything]).image_memory_barriers(&fresh));
            // New pictures hold nothing: no light, and no surface (a distance of none), wherever
            // no pass writes. (The passes go over the rows the camera draws on, and the raster
            // pass looks a few pixels round the one it draws: see `traced_light`.)
            if !new.is_empty() {
                // (New guides are given what changes nothing instead, as `neutral_guides` gives
                // them, in the rows no pass writes. One clear each: two of one picture have no
                // order between them.)
                let guides: Vec<vk::Image> = self.guides.iter().filter(|_| new_guides).flat_map(|(_, guides)| guides.iter().map(|g| g.image)).collect();
                for &image in new.iter().filter(|image| !guides.contains(image)) {
                    d.cmd_clear_color_image(cmd, image, vk::ImageLayout::GENERAL, &vk::ClearColorValue { float32: [0.0; 4] }, &[whole]);
                }
                for (&image, value) in guides.iter().zip(NEUTRAL_GUIDES) {
                    d.cmd_clear_color_image(cmd, image, vk::ImageLayout::GENERAL, &vk::ClearColorValue { float32: value }, &[whole]);
                }
                let cleared = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER | vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE);
                d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[cleared]));
            }
        }

        let pixel_angle = 2.0 / (scene.view[3].abs().max(1.0) * scene.projection[2].abs().max(1e-6));
        let mut flags = options.debug & 15 | (options.debug >> 4 & 0xFFFF) << 8;
        if options.flip {
            flags |= 16;
        }
        if options.guides {
            flags |= 32;
        }
        // (What is not in the scene is not looked for: a ray for each costs, even into nothing.)
        if scene.parts[SEE_THROUGH] > 0 {
            flags |= 64;
        }
        if scene.parts[GLOWS] > 0 {
            flags |= 128;
        }
        if scene.records.iter().any(|r| r.flags & REFLECTS_ONLY != 0) {
            flags |= 1 << 25;
        }
        // (Bits 26-31: how far Mario's shadow has gone over to the game's, see `PLAYER`.)
        flags |= scene.player_air.min(63) << 26;
        // (Another scene, or the first: how open the one before was says nothing of it.)
        if !self.went_on || !scene.continued {
            flags |= 1 << 24;
        }
        self.went_on = true;
        let constants = Constants {
            view: scene.view,
            projection: scene.projection,
            jitter: scene.jitter,
            width: extent.width,
            height: rows,
            frame: self.frame as u32,
            bounces: options.bounces,
            paths: options.paths.clamp(1, 4),
            flags,
            records: scene.records.len() as u32,
            corners,
            light_gain: options.light_gain,
            sky_gain: options.sky_gain,
            pixel_angle,
            light_record: scene.light_record,
            jitter_before: self.jitter_before,
            glow_record: scene.parts[..GLOWS].iter().sum(),
            rate: options.rate,
            phase: if options.rate > 1 { PHASES[(self.frame % 4) as usize] } else { 0 },
            glows: scene.parts[GLOWS],
            sun_turn: scene.sun_turn,
        };
        self.jitter_before = scene.jitter;
        let push = |layout: vk::PipelineLayout, bytes: &[u8]| unsafe { d.cmd_push_constants(cmd, layout, vk::ShaderStageFlags::COMPUTE, 0, bytes) };
        let constant_bytes: &[u8] = unsafe { std::slice::from_raw_parts((&constants as *const Constants).cast(), std::mem::size_of::<Constants>()) };
        // (The corners' vertex work too, which the sky and the trace read.)
        let compute_to_build = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::ACCELERATION_STRUCTURE_BUILD_KHR | vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::ACCELERATION_STRUCTURE_READ_KHR);
        let build_to_build = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ACCELERATION_STRUCTURE_BUILD_KHR)
            .src_access_mask(vk::AccessFlags2::ACCELERATION_STRUCTURE_WRITE_KHR)
            .dst_stage_mask(vk::PipelineStageFlags2::ACCELERATION_STRUCTURE_BUILD_KHR)
            .dst_access_mask(vk::AccessFlags2::ACCELERATION_STRUCTURE_READ_KHR);
        let build_to_compute = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ACCELERATION_STRUCTURE_BUILD_KHR)
            .src_access_mask(vk::AccessFlags2::ACCELERATION_STRUCTURE_WRITE_KHR)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(vk::AccessFlags2::ACCELERATION_STRUCTURE_READ_KHR | vk::AccessFlags2::SHADER_READ);
        let compute_to_compute = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE);
        // (The groups of the dispatch that traces the layer again are read from the buffer the
        // picking wrote.)
        let picked_to_fix = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER | vk::PipelineStageFlags2::DRAW_INDIRECT)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::INDIRECT_COMMAND_READ);
        let memory_barrier = |b: vk::MemoryBarrier2| unsafe { d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[b])) };

        let mut timer = self.timer.take();
        let mut mark = |n: usize| {
            if let Some(t) = timer.as_mut() {
                if n == 0 {
                    t.begin(d, cmd, f);
                }
                t.mark(d, cmd, f, n);
            }
        };
        mark(0);
        unsafe {
            // The scene's corners.
            d.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &[set], &[]);
            push(self.layout, constant_bytes);
            if corners > 0 {
                d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.scene_pipeline);
                let groups = corners.div_ceil(64);
                let across = groups.min(32768);
                d.cmd_dispatch(cmd, across, groups.div_ceil(across), 1);
            }
            memory_barrier(compute_to_build);
            mark(1);

            // The structures: the parts', then the scene's of them.
            let mut infos = Vec::new();
            let mut part_ranges: Vec<&[vk::AccelerationStructureBuildRangeInfoKHR]> = Vec::new();
            for part in 0..PARTS {
                if geometries[part].is_empty() {
                    continue;
                }
                let Some(blas) = self.blas[part].as_ref() else { continue };
                infos.push(
                    vk::AccelerationStructureBuildGeometryInfoKHR::default()
                        .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
                        .flags(build_flags)
                        .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                        .dst_acceleration_structure(blas.handle)
                        .geometries(&geometries[part])
                        .scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch_address + scratch_at[part] }),
                );
                part_ranges.push(&ranges[part]);
            }
            if !infos.is_empty() {
                rt.accel.cmd_build_acceleration_structures(cmd, &infos, &part_ranges);
            }
            memory_barrier(build_to_build);
            mark(2);
            let tlas = self.tlas.as_ref().ok_or("no top-level structure")?;
            let tlas_info = tlas_info
                .dst_acceleration_structure(tlas.handle)
                .scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch_address + scratch_at[PARTS] });
            let tlas_range = [vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(instances.len() as u32)];
            rt.accel.cmd_build_acceleration_structures(cmd, &[tlas_info], &[&tlas_range]);
            memory_barrier(build_to_compute);
            mark(3);

            // Which of the draws give light of their own, from their corners' vertex work and what
            // lies on them in the scene.
            static GIVES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            // (A group of threads a draw, a place on it each; then a thread a draw.)
            if !scene.records.is_empty() && *GIVES.get_or_init(|| std::env::var_os("SB4_PT_GIVES").is_none_or(|v| v != "0")) {
                let records = (scene.records.len() as u32).min(gpu.limits.max_compute_work_group_count[0]);
                d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.material_pipelines[0]);
                d.cmd_dispatch(cmd, records, 1, 1);
                memory_barrier(compute_to_compute);
                d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.material_pipelines[1]);
                d.cmd_dispatch(cmd, (scene.records.len() as u32).div_ceil(64), 1, 1);
            }
            memory_barrier(compute_to_compute);
            mark(4);

            // The sky, then each pixel's light.
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.sky_pipeline);
            d.cmd_dispatch(cmd, SKY_SIZE / 8, SKY_SIZE / 8, 1);
            memory_barrier(compute_to_compute);
            mark(5);
            // (The layer seen through, for one pixel in every `LAYER_STEP` by as many, after the
            // pixels' first surfaces, whose distance it looks up to.)
            let [mut direct, bounce, layer, pick, fix] = pipelines;
            if options.guides && self.guides_pipeline != vk::Pipeline::null() {
                direct = self.guides_pipeline;
            }
            for (n, (pipeline, rate)) in [(direct, 1), (layer, LAYER_STEP), (bounce, options.rate)].into_iter().enumerate() {
                if n != 1 || scene.parts[SEE_THROUGH] > 0 {
                    d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline);
                    d.cmd_dispatch(cmd, extent.width.div_ceil(8 * rate), rows.div_ceil(8 * rate), 1);
                    if n == 1 {
                        // The pixels between the traced ones where those round them disagree
                        // are picked, then traced, in groups of threads that are all of such
                        // pixels (see `cs_layer`). The number of groups is what the picking
                        // found.
                        memory_barrier(compute_to_compute);
                        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pick);
                        d.cmd_dispatch(cmd, extent.width.div_ceil(8 * rate), rows.div_ceil(8 * rate), 1);
                        memory_barrier(picked_to_fix);
                        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, fix);
                        d.cmd_dispatch_indirect(cmd, met_buffer, layer_at + 4);
                    }
                    // (The layer and the light from around read the same, write different
                    // pictures, and wait for each other for nothing: the barrier after the
                    // second serves both.)
                    if n != 1 {
                        memory_barrier(compute_to_compute);
                    }
                }
                mark(6 + n);
            }
        }
        self.copy_emits(gpu, cmd, scene);
        self.copy_layer(gpu, cmd, met_buffer, layer_at, extent.width * rows);

        // Denoised over time and space (or shown as traced).
        self.timer = timer;
        let denoised = self.denoise(gpu, cmd, f, scene, &constants, options);
        denoised?;
        self.shown = true;
        // (Read by the raster pass, and by DLSS Ray Reconstruction's compute shaders after it.)
        let done = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER | vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ);
        unsafe { d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[done])) };
        // (As traced, for DLSS Ray Reconstruction, no history is kept, unless it is denoised for
        // the pictures between too.)
        self.between = options.between && !options.denoise;
        self.last = options.denoise || self.between;
        Ok(())
    }

    /// Development aid (`SB4_PT_LAYER`): every few seconds, copies the head of `layer_work` back (the
    /// number of pixels `cs_layer_pick` picked, and the counts a shader of the aid's own keeps in
    /// the words after), for [`Tracer::say_layer`] to say once the copy is done.
    fn copy_layer(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, met: vk::Buffer, at: u64, pixels: u32) {
        static WANTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*WANTED.get_or_init(|| std::env::var_os("SB4_PT_LAYER").is_some()) || self.frame % 300 != 150 || self.layer_said.is_some() {
            return;
        }
        let Ok(host) = gpu.create_host_buffer(1 << 12, vk::BufferUsageFlags::TRANSFER_DST) else { return };
        let to_copy = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .dst_access_mask(vk::AccessFlags2::TRANSFER_READ);
        unsafe {
            gpu.device.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[to_copy]));
            gpu.device.cmd_copy_buffer(cmd, met, host.buffer, &[vk::BufferCopy { src_offset: at, dst_offset: 0, size: u64::from(LAYER_HEAD) * 4 }]);
        }
        self.layer_said = Some((host, self.frame, pixels));
    }

    /// Says what [`Tracer::copy_layer`] copied, once the frame it was copied in is done.
    fn say_layer(&mut self, gpu: &Gpu) {
        if self.layer_said.as_ref().is_none_or(|(_, at, _)| self.frame < at + FRAMES_IN_FLIGHT as u64 + 2) {
            return;
        }
        let Some((mut host, at, pixels)) = self.layer_said.take() else { return };
        let bytes = host.read(LAYER_HEAD as usize * 4).to_vec();
        let words: Vec<u32> = bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let traced = u64::from(pixels.div_ceil(LAYER_STEP * LAYER_STEP));
        eprintln!(
            "[trace] frame {at}: the layer traced again for {} of {} pixels (of {} not traced first); counts of the aid's shader: {:?}",
            words[0],
            pixels,
            u64::from(pixels) - traced,
            &words[4..]
        );
        gpu.destroy_host_buffer(&mut host);
    }

    /// Development aid (`SB4_PT_EMITS`): every few seconds, copies what `cs_material` told of this
    /// frame's records back, for [`Tracer::say_emits`] to say once the copy is done.
    fn copy_emits(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, scene: &Scene) {
        static WANTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*WANTED.get_or_init(|| std::env::var_os("SB4_PT_EMITS").is_some()) || self.frame % 600 != 300 || self.emits_said.is_some() {
            return;
        }
        let Some(emits) = self.emits.as_ref() else { return };
        let size = scene.records.len() as u64 * EMITS_SIZE;
        if size == 0 || size > emits.size {
            return;
        }
        let Ok(host) = gpu.create_host_buffer(size.next_power_of_two().max(1 << 12), vk::BufferUsageFlags::TRANSFER_DST) else { return };
        let to_copy = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .dst_access_mask(vk::AccessFlags2::TRANSFER_READ);
        unsafe {
            gpu.device.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[to_copy]));
            gpu.device.cmd_copy_buffer(cmd, emits.buffer, host.buffer, &[vk::BufferCopy { src_offset: 0, dst_offset: 0, size }]);
        }
        self.emits_said = Some((host, self.frame, scene.records.iter().map(|r| (r.flags, r.corners)).collect()));
    }

    /// Says what [`Tracer::copy_emits`] copied, once the frame it was copied in is done: each solid
    /// record the game's lights do not light, how much it gives light of its own and the colour it
    /// was told by.
    fn say_emits(&mut self, gpu: &Gpu) {
        if self.emits_said.as_ref().is_none_or(|(_, at, _)| self.frame < at + FRAMES_IN_FLIGHT as u64 + 2) {
            return;
        }
        let Some((mut host, at, records)) = self.emits_said.take() else { return };
        let bytes = host.read(records.len() * EMITS_SIZE as usize).to_vec();
        let float = |i: usize| f32::from_le_bytes([bytes[i * 4], bytes[i * 4 + 1], bytes[i * 4 + 2], bytes[i * 4 + 3]]);
        let mut said = 0;
        for (r, &(flags, corners)) in records.iter().enumerate() {
            if flags & SOLID == 0 || flags & LIT != 0 {
                continue;
            }
            let [gives, red, green, blue, glow_red, glow_green, glow_blue] = [0, 1, 2, 3, 4, 5, 6].map(|k| float(r * 8 + k));
            if corners >= 300 || gives > 0.0 {
                let moving = if flags & MOVING != 0 { ", its textures move" } else { "" };
                eprintln!("[trace] frame {at} record {r}: {} triangles, gives {gives:.2}, colour {red:.2} {green:.2} {blue:.2}, of it glows {glow_red:.2} {glow_green:.2} {glow_blue:.2}{moving}", corners / 3);
                said += 1;
            }
        }
        eprintln!("[trace] frame {at}: {said} of {} records said", records.len());
        gpu.destroy_host_buffer(&mut host);
    }

    /// The denoiser (denoise.wgsl): this frame's light joined with the last frames' where the
    /// surface was seen then too, an edge-aware filter of growing steps over that, and the light
    /// put together for the raster pass. (As traced, where it is not to be denoised, only the
    /// last: and denoised besides for the pictures between, see [`Options::between`].)
    fn denoise(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, f: usize, scene: &Scene, trace: &Constants, options: Options) -> Result<()> {
        let d = &gpu.device;
        let this = self.this();
        let last = 1 - this;
        let t = self.targets.as_ref().ok_or("no targets")?;
        let guide = &t.guide[this];
        // What each pass reads and writes (see denoise.wgsl), a set each: the temporal pass, the
        // filter's steps, back and forth between the filter's pictures, and the last.
        // (Those of the game's own denoiser only where its pictures are there: see
        // `Targets::history`. A pass that does not run has no set written.)
        let between = options.between && !options.denoise;
        let history = t.history.as_ref().filter(|_| options.denoise || between);
        let denoise = options.denoise && history.is_some();
        let mut passes: Vec<Option<(Vec<&Image>, Vec<&Image>)>> = Vec::new();
        let mut denoised = None;
        match history {
            Some(h) => {
                passes.push(Some((
                    vec![&t.direct, &t.around, &t.specular, guide, &t.guide[last], &h.light[last][0], &h.light[last][1], &h.lights[last], &t.motion, &h.moments[last]],
                    vec![&h.filter[0][0], &h.filter[0][1], &h.lights[this], &h.moments[this]],
                )));
                for step in 0..FILTER_STEPS {
                    let (from, to) = (&h.filter[step % 2], &h.filter[1 - step % 2]);
                    passes.push(Some((vec![&from[0], &from[1], guide, &h.moments[this]], vec![&to[0], &to[1], &h.light[this][0], &h.light[this][1]])));
                }
                let smoothed = &h.filter[FILTER_STEPS % 2];
                denoised = Some([&h.lights[this], &smoothed[0], &smoothed[1]]);
            }
            None => passes.extend((0..=FILTER_STEPS).map(|_| None)),
        }
        let [lights, around, specular] = denoised.filter(|_| denoise).unwrap_or([&t.direct, &t.around, &t.specular]);
        passes.push(Some((vec![lights, around, specular, guide, &t.shade, &t.highlight], vec![&t.shown[0], &t.shown[1]])));
        // (And denoised, for the pictures between, where it is shown as traced: see
        // `Options::between`.)
        passes.push(match (denoised, &t.between) {
            (Some(denoised), Some(pictures)) if between => Some((vec![denoised[0], denoised[1], denoised[2], guide, &t.shade, &t.highlight], vec![&pictures[0], &pictures[1]])),
            _ => None,
        });
        let between = passes.last().is_some_and(Option::is_some);
        // (Every binding holds a picture: one a pass has no use for, any that it reads already, or
        // one that it neither reads nor writes.)
        let infos: Vec<Option<Vec<vk::DescriptorImageInfo>>> = passes
            .iter()
            .map(|pass| {
                let (read, written) = pass.as_ref()?;
                let info = |i: &Image| vk::DescriptorImageInfo { sampler: vk::Sampler::null(), image_view: i.view, image_layout: vk::ImageLayout::GENERAL };
                let filled = |images: &[&Image], n: usize, rest: &Image| (0..n).map(|i| info(images.get(i).copied().unwrap_or(rest))).collect::<Vec<_>>();
                let mut all = filled(read, DENOISE_READ, guide);
                // (The last pass writes to two of the four: the others hold the picture of where
                // each surface was, which it has no use for.)
                all.extend(filled(written, DENOISE_IMAGES - DENOISE_READ, &t.motion));
                Some(all)
            })
            .collect();
        let writes: Vec<vk::WriteDescriptorSet> = infos
            .iter()
            .zip(&self.denoise_sets[f])
            .filter_map(|(infos, &set)| Some((infos.as_ref()?, set)))
            .flat_map(|(infos, set)| {
                [(0, DENOISE_READ, vk::DescriptorType::SAMPLED_IMAGE), (DENOISE_READ, DENOISE_IMAGES, vk::DescriptorType::STORAGE_IMAGE)].map(|(from, to, ty)| {
                    vk::WriteDescriptorSet::default().dst_set(set).dst_binding(from as u32).descriptor_type(ty).image_info(&infos[from..to])
                })
            })
            .collect();
        unsafe { d.update_descriptor_sets(&writes, &[]) };

        let mut flags = 0;
        if !self.last || !scene.continued {
            // Nothing of the frames before.
            flags |= 1;
        }
        if !denoise {
            flags |= 2;
        }
        let base = DenoiseConstants {
            width: trace.width,
            height: trace.height,
            step: 0,
            flags,
            rate: trace.rate,
            phase: trace.phase,
            spare: [0; 2],
            ray: pixel_ray(scene.view, scene.projection, scene.jitter),
        };
        let groups = (trace.width.div_ceil(8), trace.height.div_ceil(8));
        let barrier = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE);
        let run = |pipeline: vk::Pipeline, set: usize, constants: DenoiseConstants| unsafe {
            let bytes: &[u8] = std::slice::from_raw_parts((&constants as *const DenoiseConstants).cast(), std::mem::size_of::<DenoiseConstants>());
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline);
            d.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::COMPUTE, self.denoise_layout, 0, &[self.denoise_sets[f][set]], &[]);
            d.cmd_push_constants(cmd, self.denoise_layout, vk::ShaderStageFlags::COMPUTE, 0, bytes);
            d.cmd_dispatch(cmd, groups.0, groups.1, 1);
            d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[barrier]));
        };
        let mut timer = self.timer.take();
        let mut mark = |n: usize| {
            if let Some(t) = timer.as_mut() {
                t.mark(d, cmd, f, n);
            }
        };
        if history.is_some() {
            run(self.temporal_pipeline, 0, base);
            mark(9);
            for step in 0..FILTER_STEPS {
                run(self.filter_pipeline, 1 + step, DenoiseConstants { step: step as u32, ..base });
                mark(10 + step);
            }
        } else {
            for n in 9..TIMER_MARKS - 1 {
                mark(n);
            }
        }
        run(self.finish_pipeline, 1 + FILTER_STEPS, base);
        if between {
            run(self.finish_pipeline, 2 + FILTER_STEPS, DenoiseConstants { flags: flags & !2, ..base });
        }
        mark(TIMER_MARKS - 1);
        self.timer = timer;
        Ok(())
    }

    pub fn destroy(&mut self, gpu: &Gpu, alloc: &mut Allocator) {
        let d = &gpu.device;
        // (Pipelines still being compiled are waited for, then thrown away with the others.)
        if let Err(e) = self.finish_compiling() {
            eprintln!("[render] {e}");
        }
        if let Some(warming) = self.warming.take() {
            let _ = warming.join();
        }
        unsafe {
            for p in [self.scene_pipeline, self.sky_pipeline, self.temporal_pipeline, self.filter_pipeline, self.finish_pipeline].into_iter().chain(self.material_pipelines).chain(self.trace_pipelines).chain(self.trace_pipelines_b).chain([self.guides_pipeline]) {
                d.destroy_pipeline(p, None);
            }
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_pipeline_layout(self.denoise_layout, None);
            d.destroy_descriptor_pool(self.pool, None);
            d.destroy_descriptor_pool(self.denoise_pool, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
            d.destroy_descriptor_set_layout(self.denoise_set_layout, None);
            d.destroy_sampler(self.sampler, None);
            if let Some(t) = self.timer.take() {
                d.destroy_query_pool(t.pool, None);
            }
        }
        for mut b in self.records.iter_mut().filter_map(Option::take).chain(self.emits_said.take().map(|said| said.0)).chain(self.layer_said.take().map(|said| said.0)) {
            gpu.destroy_host_buffer(&mut b);
        }
        for b in self.instances.iter_mut().filter_map(Option::take).chain(self.corners.take()).chain(self.made.take()).chain(self.emits.take()).chain(self.gathered.take()).chain(self.scratch.take()) {
            b.destroy(gpu);
        }
        self.stand_in.destroy(gpu);
        self.openness.destroy(gpu);
        for a in self.blas.iter_mut().filter_map(Option::take).chain(self.tlas.take()) {
            a.destroy(gpu);
        }
        if let Some(sky) = self.sky.take() {
            gpu.destroy_image(alloc, &sky);
        }
        if let Some(t) = self.targets.take() {
            for image in t.images() {
                gpu.destroy_image(alloc, image);
            }
            t.met.destroy(gpu);
        }
        if let Some((_, guides)) = self.guides.take() {
            for image in &guides {
                gpu.destroy_image(alloc, image);
            }
        }
        self.collect(gpu, alloc, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_have_the_rows_the_camera_draws_on() {
        let target = vk::Extent2D { width: 1920, height: 1251 };
        // The game's viewport, 456 of the console's 528 lines.
        assert_eq!(rows_of([0.0, 0.0, 1920.0, 1080.0], target), 1080);
        // (Part of a row is a row; one given upside down is the same rows.)
        assert_eq!(rows_of([0.0, 0.0, 1920.0, 1079.4], target), 1080);
        assert_eq!(rows_of([0.0, 1080.0, 1920.0, -1080.0], target), 1080);
        // One lower on the target reaches further down it.
        assert_eq!(rows_of([0.0, 100.0, 1920.0, 1080.0], target), 1180);
        // All of the target, or past it, or nothing that makes sense: all of its rows.
        assert_eq!(rows_of([0.0, 0.0, 1920.0, 1251.0], target), 1251);
        assert_eq!(rows_of([0.0, 0.0, 1920.0, 4000.0], target), 1251);
        assert_eq!(rows_of([0.0, 0.0, 1920.0, f32::NAN], target), 1251);
        assert_eq!(rows_of([0.0, -50.0, 1920.0, 20.0], target), 1251);
    }

    /// The denoiser puts a pixel where the tracer's ray through it goes (`camera_ray` in
    /// pathtrace.wgsl, worked out here the same way), for a viewport taken down as Vulkan's and
    /// one moved and shifted.
    #[test]
    fn the_denoiser_finds_a_pixels_place_where_the_ray_through_it_goes() {
        let projection = [1.1, 0.02, 2.4, -0.01];
        for (view, jitter) in [([0.0, 898.0, 2283.0, -898.0], [0.0, 0.0]), ([12.0, 40.0, 1280.0, 720.0], [0.0004, -0.0007])] {
            let ray = pixel_ray(view, projection, jitter);
            for (x, y) in [(0u32, 0u32), (640, 360), (1279, 700)] {
                let ndc = [(x as f32 + 0.5 - view[0]) / view[2] * 2.0 - 1.0 - jitter[0], (y as f32 + 0.5 - view[1]) / view[3] * 2.0 - 1.0 - jitter[1]];
                let there = [(ndc[0] + projection[1]) / projection[0], (-ndc[1] + projection[3]) / projection[2]];
                let found = [x as f32 * ray[0] + ray[1], y as f32 * ray[2] + ray[3]];
                assert!((there[0] - found[0]).abs() < 1e-4 && (there[1] - found[1]).abs() < 1e-4, "{there:?} {found:?}");
            }
        }
    }

    /// The layer seen through is traced for some of the pixels and again for others (pathtrace.wgsl's
    /// `cs_layer`, `cs_layer_pick`, `cs_layer_fix`), which keep their lists after the pixels' records
    /// in one buffer: the list has room for every pixel the layer is not traced for first, the part
    /// starts where a storage buffer's offset may, and the shader says the same numbers.
    #[test]
    fn the_layers_list_has_room_for_every_pixel_it_may_pick() {
        for (width, rows) in [(2283u32, 898u32), (1920, 1080), (1, 1), (7, 5), (640, 481)] {
            let (at, bytes) = layer_work_at(width, rows);
            assert_eq!(at % 256, 0);
            assert!(at >= u64::from(width) * u64::from(rows) * MET_BYTES);
            let traced = u64::from(width.div_ceil(LAYER_STEP)) * u64::from(rows.div_ceil(LAYER_STEP));
            let words = bytes / 4;
            let others = u64::from(width) * u64::from(rows) - traced;
            // (The head, eight words for each traced pixel, then the list.)
            assert!(words >= u64::from(LAYER_HEAD) + traced * 8 + others, "{width}x{rows}");
        }
        let source = include_str!("../shaders/pathtrace.wgsl");
        assert!(source.contains(&format!("const LAYER_STEP: u32 = {LAYER_STEP}u;")));
        assert!(source.contains(&format!("const LAYER_HEAD: u32 = {LAYER_HEAD}u;")) && source.contains("const LAYER_WORDS: u32 = 8u;"));
    }

    #[test]
    fn every_pixel_has_its_turn_at_the_light_from_around() {
        let mut turns = PHASES;
        turns.sort_unstable();
        assert_eq!(turns, [0, 1, 2, 3]);
        // No two pictures in a row trace pixels side by side: the one across from each other.
        for (a, b) in PHASES.iter().zip(PHASES.iter().skip(1)).step_by(2) {
            assert_eq!(a ^ b, 3);
        }
    }
}
