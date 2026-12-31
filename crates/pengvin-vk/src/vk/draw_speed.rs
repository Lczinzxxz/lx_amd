//! (Test, `win-check --draw-speed`) What starting a draw costs on this driver, by what changes between two draws: programs as
//! shader objects or in pipelines, constants, state, targets. The triangles are a few pixels, so the start is all there is.
use ash::vk::{self as avk, Handle};

use super::context::VkContext;

const VERTEX: &[u32] = &include!("draw_speed.vert.spv.inc");
const MESH: &[u32] = &include!("draw_speed.mesh.spv.inc");
const PIXEL: &[u32] = &include!("draw_speed.frag.spv.inc");
const SIDE: u32 = 256;
const DRAWS: u32 = 8000;

pub fn check(ctx: &VkContext) -> Result<(), String> {
    // SAFETY: the context's own device, loaded through its own loader; made things live until the process ends.
    unsafe { run(ctx) }
}

/// What changes at each draw.
#[derive(Clone, Copy, Default)]
struct Each {
    mesh: bool,
    pipelines: bool,
    /// Every draw says its programs, though they are the same.
    again: bool,
    pixel: bool,
    front: bool,
    push: u32,
    write: bool,
    cull: bool,
    bias: bool,
    viewport: bool,
    blend: bool,
    indirect: bool,
    /// The arguments lie on the card, not in the machine's memory.
    near: bool,
    /// So many draws in each call.
    calls_of: u32,
    counted: bool,
    linked: bool,
    moving: bool,
    sets: bool,
    targets: usize,
}

unsafe fn run(ctx: &VkContext) -> Result<(), String> {
    let get = ctx.inst.get_device_proc_addr;
    let mut load = |name: &std::ffi::CStr| unsafe { get(ctx.device, name.as_ptr()) }.map_or(std::ptr::null(), |f| f as *const std::ffi::c_void);
    let raw = avk::Device::from_raw(ctx.device as u64);
    let dev = unsafe { ash::Device::load_with(&mut load, raw) };
    let objects = ash::ext::shader_object::DeviceFn::load(&mut load);
    let state3 = ash::ext::extended_dynamic_state3::DeviceFn::load(&mut load);
    let input = ash::ext::vertex_input_dynamic_state::DeviceFn::load(&mut load);
    let meshes = ash::ext::mesh_shader::DeviceFn::load(&mut load);
    let fail = |what: &'static str| move |why: avk::Result| format!("{what}: {why}");
    type S = avk::ShaderStageFlags;
    let push = [avk::PushConstantRange { stage_flags: S::ALL, offset: 0, size: 260 }];
    let binding = [avk::DescriptorSetLayoutBinding::default().binding(0).descriptor_type(avk::DescriptorType::STORAGE_BUFFER).descriptor_count(1).stage_flags(S::ALL)];
    let set_layout = unsafe { dev.create_descriptor_set_layout(&avk::DescriptorSetLayoutCreateInfo::default().bindings(&binding), None) }.map_err(fail("set layout"))?;
    let set_layouts = [set_layout];
    let layout = unsafe { dev.create_pipeline_layout(&avk::PipelineLayoutCreateInfo::default().push_constant_ranges(&push).set_layouts(&set_layouts), None) }.map_err(fail("layout"))?;
    let sizes = [avk::DescriptorPoolSize { ty: avk::DescriptorType::STORAGE_BUFFER, descriptor_count: 2 }];
    let pool = unsafe { dev.create_descriptor_pool(&avk::DescriptorPoolCreateInfo::default().max_sets(2).pool_sizes(&sizes), None) }.map_err(fail("pool"))?;
    let two = [set_layout; 2];
    let sets = unsafe { dev.allocate_descriptor_sets(&avk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&two)) }.map_err(fail("sets"))?;
    let host = (avk::MemoryPropertyFlags::HOST_VISIBLE | avk::MemoryPropertyFlags::HOST_COHERENT).as_raw();
    let args = ctx.create_buffer(4096, (avk::BufferUsageFlags::INDIRECT_BUFFER | avk::BufferUsageFlags::STORAGE_BUFFER).as_raw(), host, true).map_err(|why| why.to_string())?;
    unsafe {
        args.mapped.cast::<[u32; 4]>().write_volatile([3, 1, 0, 0]);
        args.mapped.cast::<[u32; 4]>().add(1).write_volatile([1, 1, 1, 0]);
    }
    let args_buffer = avk::Buffer::from_raw(args.buffer as u64);
    // 8000 draws of each kind on the card, and the count.
    let near_size = 32 * u64::from(DRAWS) + 64;
    let usage = avk::BufferUsageFlags::INDIRECT_BUFFER | avk::BufferUsageFlags::TRANSFER_DST;
    let near = ctx.create_buffer(near_size as _, usage.as_raw(), avk::MemoryPropertyFlags::DEVICE_LOCAL.as_raw(), false).map_err(|why| why.to_string())?;
    let near_buffer = avk::Buffer::from_raw(near.buffer as u64);
    let far = ctx.create_buffer(near_size as _, avk::BufferUsageFlags::TRANSFER_SRC.as_raw(), host, true).map_err(|why| why.to_string())?;
    unsafe {
        for k in 0..DRAWS as usize {
            far.mapped.cast::<[u32; 4]>().add(k).write_volatile([3, 1, 0, 0]);
            far.mapped.cast::<[u32; 4]>().add(DRAWS as usize + k).write_volatile([1, 1, 1, 0]);
        }
        far.mapped.cast::<u32>().add(8 * DRAWS as usize).write_volatile(1);
    }
    ctx.submit_one_shot(ctx.graphics_queue(), |own| unsafe {
        dev.cmd_copy_buffer(avk::CommandBuffer::from_raw(own as u64), avk::Buffer::from_raw(far.buffer as u64), near_buffer, &[avk::BufferCopy { src_offset: 0, dst_offset: 0, size: near_size }]);
        Ok(())
    })
    .map_err(|why| why.to_string())?;
    for set in &sets {
        let at = [avk::DescriptorBufferInfo { buffer: args_buffer, offset: 0, range: 256 }];
        unsafe { dev.update_descriptor_sets(&[avk::WriteDescriptorSet::default().dst_set(*set).descriptor_type(avk::DescriptorType::STORAGE_BUFFER).buffer_info(&at)], &[]) };
    }
    let queries = unsafe { dev.create_query_pool(&avk::QueryPoolCreateInfo::default().query_type(avk::QueryType::TIMESTAMP).query_count(2), None) }.map_err(fail("queries"))?;
    // Two of each program, told apart by a constant.
    let entry = [avk::SpecializationMapEntry { constant_id: 0, offset: 0, size: 4 }];
    let shifts = [0.0f32.to_ne_bytes(), 0.25f32.to_ne_bytes()];
    let special = shifts.each_ref().map(|data| avk::SpecializationInfo::default().map_entries(&entry).data(data));
    let bytes = |code: &'static [u32]| unsafe { std::slice::from_raw_parts(code.as_ptr().cast::<u8>(), code.len() * 4) };
    let object = |stage: S, next: S, code: &'static [u32], which: usize| {
        let flags = if stage == S::MESH_EXT { avk::ShaderCreateFlagsEXT::NO_TASK_SHADER } else { avk::ShaderCreateFlagsEXT::empty() };
        let info = avk::ShaderCreateInfoEXT::default().flags(flags).stage(stage).next_stage(next).code_type(avk::ShaderCodeTypeEXT::SPIRV).code(bytes(code)).name(c"main")
            .set_layouts(&set_layouts).push_constant_ranges(&push).specialization_info(&special[which]);
        let mut made = avk::ShaderEXT::null();
        unsafe { (objects.create_shaders_ext)(raw, 1, &info, std::ptr::null(), &mut made) }.result().map(|()| made).map_err(fail("shader object"))
    };
    let vertex = [object(S::VERTEX, S::FRAGMENT, VERTEX, 0)?, object(S::VERTEX, S::FRAGMENT, VERTEX, 1)?];
    let mesh = [object(S::MESH_EXT, S::FRAGMENT, MESH, 0)?, object(S::MESH_EXT, S::FRAGMENT, MESH, 1)?];
    let pixel = [object(S::FRAGMENT, S::empty(), PIXEL, 0)?, object(S::FRAGMENT, S::empty(), PIXEL, 1)?];
    // The same linked: one pair for each of the four combinations.
    let linked = |stage: S, code: &'static [u32], front: usize, back: usize| -> Result<[avk::ShaderEXT; 2], String> {
        let flags = avk::ShaderCreateFlagsEXT::LINK_STAGE | if stage == S::MESH_EXT { avk::ShaderCreateFlagsEXT::NO_TASK_SHADER } else { avk::ShaderCreateFlagsEXT::empty() };
        let one = |flags, stage, next, code: &'static [u32], which: usize| avk::ShaderCreateInfoEXT::default().flags(flags).stage(stage).next_stage(next)
            .code_type(avk::ShaderCodeTypeEXT::SPIRV).code(bytes(code)).name(c"main").set_layouts(&set_layouts).push_constant_ranges(&push).specialization_info(&special[which]);
        let infos = [one(flags, stage, S::FRAGMENT, code, front), one(avk::ShaderCreateFlagsEXT::LINK_STAGE, S::FRAGMENT, S::empty(), PIXEL, back)];
        let mut made = [avk::ShaderEXT::null(); 2];
        unsafe { (objects.create_shaders_ext)(raw, 2, infos.as_ptr(), std::ptr::null(), made.as_mut_ptr()) }.result().map(|()| made).map_err(fail("linked"))
    };
    let mut pairs = [[[avk::ShaderEXT::null(); 2]; 4]; 2];
    for k in 0..4 {
        pairs[0][k] = linked(S::VERTEX, VERTEX, k & 1, k >> 1)?;
        pairs[1][k] = linked(S::MESH_EXT, MESH, k & 1, k >> 1)?;
    }
    let module = |code| unsafe { dev.create_shader_module(&avk::ShaderModuleCreateInfo::default().code(code), None) }.map_err(fail("module"));
    let modules = [module(VERTEX)?, module(MESH)?, module(PIXEL)?];

    // Four pictures and a depth one.
    let picture = |format: avk::Format, usage, aspect| -> Result<(avk::Image, avk::ImageView), String> {
        let info = avk::ImageCreateInfo::default().image_type(avk::ImageType::TYPE_2D).format(format).extent(avk::Extent3D { width: SIDE, height: SIDE, depth: 1 })
            .mip_levels(1).array_layers(1).samples(avk::SampleCountFlags::TYPE_1).usage(usage);
        let image = unsafe { dev.create_image(&info, None) }.map_err(fail("image"))?;
        let needs = unsafe { dev.get_image_memory_requirements(image) };
        let kind = ctx.find_memory_type(needs.memory_type_bits, avk::MemoryPropertyFlags::DEVICE_LOCAL.as_raw(), 0).ok_or("no card memory")?;
        let memory = unsafe { dev.allocate_memory(&avk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(kind as u32), None) }.map_err(fail("memory"))?;
        unsafe { dev.bind_image_memory(image, memory, 0) }.map_err(fail("bind"))?;
        let range = avk::ImageSubresourceRange { aspect_mask: aspect, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
        let view = unsafe { dev.create_image_view(&avk::ImageViewCreateInfo::default().image(image).view_type(avk::ImageViewType::TYPE_2D).format(format).subresource_range(range), None) }
            .map_err(fail("view"))?;
        Ok((image, view))
    };
    let (rgba, d32) = (avk::Format::R8G8B8A8_UNORM, avk::Format::D32_SFLOAT);
    let colours = (0..4).map(|_| picture(rgba, avk::ImageUsageFlags::COLOR_ATTACHMENT, avk::ImageAspectFlags::COLOR)).collect::<Result<Vec<_>, _>>()?;
    let depth = picture(d32, avk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT, avk::ImageAspectFlags::DEPTH)?;
    let area = avk::Rect2D { offset: avk::Offset2D::default(), extent: avk::Extent2D { width: SIDE, height: SIDE } };
    let view_port = |far: f32| [avk::Viewport { x: 0.0, y: 0.0, width: SIDE as f32, height: SIDE as f32, min_depth: 0.0, max_depth: far }];

    let pipeline = |is_mesh: bool, front: usize, back: usize, targets: usize| -> Result<avk::Pipeline, String> {
        let stage = |stage, module, which: usize| avk::PipelineShaderStageCreateInfo::default().stage(stage).module(module).name(c"main").specialization_info(&special[which]);
        let stages = [if is_mesh { stage(S::MESH_EXT, modules[1], front) } else { stage(S::VERTEX, modules[0], front) }, stage(S::FRAGMENT, modules[2], back)];
        let formats = [rgba; 4];
        let mut rendering = avk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats[..targets]).depth_attachment_format(d32);
        let blend = [avk::PipelineColorBlendAttachmentState::default().color_write_mask(avk::ColorComponentFlags::RGBA); 4];
        let inputs = avk::PipelineVertexInputStateCreateInfo::default();
        let assembly = avk::PipelineInputAssemblyStateCreateInfo::default().topology(avk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = avk::PipelineViewportStateCreateInfo::default();
        let raster = avk::PipelineRasterizationStateCreateInfo::default().line_width(1.0);
        let samples = avk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(avk::SampleCountFlags::TYPE_1);
        let test = avk::PipelineDepthStencilStateCreateInfo::default().depth_test_enable(true).depth_write_enable(true).depth_compare_op(avk::CompareOp::ALWAYS);
        let blending = avk::PipelineColorBlendStateCreateInfo::default().attachments(&blend[..targets]);
        type D = avk::DynamicState;
        let free = [D::VIEWPORT_WITH_COUNT, D::SCISSOR_WITH_COUNT, D::DEPTH_WRITE_ENABLE, D::CULL_MODE, D::DEPTH_BIAS, D::COLOR_BLEND_ENABLE_EXT];
        let dynamic = avk::PipelineDynamicStateCreateInfo::default().dynamic_states(&free);
        let made = avk::GraphicsPipelineCreateInfo::default().push_next(&mut rendering).stages(&stages).vertex_input_state(&inputs).input_assembly_state(&assembly)
            .viewport_state(&viewport).rasterization_state(&raster).multisample_state(&samples).depth_stencil_state(&test).color_blend_state(&blending)
            .dynamic_state(&dynamic).layout(layout);
        unsafe { dev.create_graphics_pipelines(avk::PipelineCache::null(), &[made], None) }.map(|p| p[0]).map_err(|(_, why)| format!("pipeline: {why}"))
    };

    let cost = |each: Each| -> Result<f64, String> {
        let mut pipes = [avk::Pipeline::null(); 4];
        if each.pipelines {
            for (k, pipe) in pipes.iter_mut().enumerate() {
                *pipe = pipeline(each.mesh, k & 1, k >> 1, each.targets)?;
            }
        }
        let front = if each.mesh { mesh } else { vertex };
        let mut best = f64::MAX;
        for _ in 0..6 {
            ctx.submit_one_shot(ctx.graphics_queue(), |own| unsafe {
                let cmd = avk::CommandBuffer::from_raw(own as u64);
                dev.cmd_reset_query_pool(cmd, queries, 0, 2);
                let ats: Vec<_> = colours[..each.targets].iter().map(|(_, view)| avk::RenderingAttachmentInfo::default().image_view(*view).image_layout(avk::ImageLayout::GENERAL)
                    .load_op(avk::AttachmentLoadOp::CLEAR).store_op(avk::AttachmentStoreOp::STORE)).collect();
                let deep = avk::RenderingAttachmentInfo::default().image_view(depth.1).image_layout(avk::ImageLayout::GENERAL).load_op(avk::AttachmentLoadOp::CLEAR)
                    .store_op(avk::AttachmentStoreOp::STORE);
                let all = avk::PipelineStageFlags2::ALL_COMMANDS;
                let any = avk::AccessFlags2::MEMORY_READ | avk::AccessFlags2::MEMORY_WRITE;
                let to: Vec<_> = colours.iter().map(|c| (c.0, avk::ImageAspectFlags::COLOR)).chain([(depth.0, avk::ImageAspectFlags::DEPTH)]).map(|(image, aspect)| {
                    avk::ImageMemoryBarrier2::default().image(image).old_layout(avk::ImageLayout::UNDEFINED).new_layout(avk::ImageLayout::GENERAL)
                        .src_stage_mask(all).dst_stage_mask(all).src_access_mask(any).dst_access_mask(any)
                        .src_queue_family_index(avk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(avk::QUEUE_FAMILY_IGNORED)
                        .subresource_range(avk::ImageSubresourceRange { aspect_mask: aspect, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 })
                }).collect();
                dev.cmd_pipeline_barrier2(cmd, &avk::DependencyInfo::default().image_memory_barriers(&to));
                dev.cmd_begin_rendering(cmd, &avk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&ats).depth_attachment(&deep));
                // All state said once: with shader objects none is taken for granted.
                dev.cmd_set_viewport_with_count(cmd, &view_port(1.0));
                dev.cmd_set_scissor_with_count(cmd, &[area]);
                dev.cmd_set_cull_mode(cmd, avk::CullModeFlags::NONE);
                dev.cmd_set_depth_write_enable(cmd, true);
                dev.cmd_set_depth_bias(cmd, 0.0, 0.0, 0.0);
                (state3.cmd_set_color_blend_enable_ext)(cmd, 0, 4, [0u32; 4].as_ptr());
                let bind = |front_at: usize, back_at: usize| {
                    if each.pipelines {
                        dev.cmd_bind_pipeline(cmd, avk::PipelineBindPoint::GRAPHICS, pipes[front_at + 2 * back_at]);
                    } else {
                        let kind = if each.mesh { S::MESH_EXT } else { S::VERTEX };
                        let two = if each.linked { pairs[usize::from(each.mesh)][front_at + 2 * back_at] } else { [front[front_at], pixel[back_at]] };
                        (objects.cmd_bind_shaders_ext)(cmd, 2, [kind, S::FRAGMENT].as_ptr(), two.as_ptr());
                    }
                };
                if !each.pipelines {
                    dev.cmd_set_front_face(cmd, avk::FrontFace::COUNTER_CLOCKWISE);
                    dev.cmd_set_primitive_topology(cmd, avk::PrimitiveTopology::TRIANGLE_LIST);
                    dev.cmd_set_primitive_restart_enable(cmd, false);
                    dev.cmd_set_rasterizer_discard_enable(cmd, false);
                    dev.cmd_set_depth_test_enable(cmd, true);
                    dev.cmd_set_depth_compare_op(cmd, avk::CompareOp::ALWAYS);
                    dev.cmd_set_depth_bounds_test_enable(cmd, false);
                    dev.cmd_set_depth_bias_enable(cmd, each.bias);
                    dev.cmd_set_stencil_test_enable(cmd, false);
                    (state3.cmd_set_polygon_mode_ext)(cmd, avk::PolygonMode::FILL);
                    (state3.cmd_set_rasterization_samples_ext)(cmd, avk::SampleCountFlags::TYPE_1);
                    (state3.cmd_set_sample_mask_ext)(cmd, avk::SampleCountFlags::TYPE_1, &1u32);
                    (state3.cmd_set_alpha_to_coverage_enable_ext)(cmd, 0);
                    (state3.cmd_set_alpha_to_one_enable_ext)(cmd, 0);
                    (state3.cmd_set_logic_op_enable_ext)(cmd, 0);
                    (state3.cmd_set_depth_clamp_enable_ext)(cmd, 0);
                    (state3.cmd_set_depth_clip_enable_ext)(cmd, 1);
                    (state3.cmd_set_color_write_mask_ext)(cmd, 0, 4, [avk::ColorComponentFlags::RGBA; 4].as_ptr());
                    (state3.cmd_set_color_blend_equation_ext)(cmd, 0, 4, [avk::ColorBlendEquationEXT::default(); 4].as_ptr());
                    (input.cmd_set_vertex_input_ext)(cmd, 0, std::ptr::null(), 0, std::ptr::null());
                    let none = [S::TESSELLATION_CONTROL, S::TESSELLATION_EVALUATION, S::GEOMETRY, S::TASK_EXT, if each.mesh { S::VERTEX } else { S::MESH_EXT }];
                    (objects.cmd_bind_shaders_ext)(cmd, 5, none.as_ptr(), [avk::ShaderEXT::null(); 5].as_ptr());
                }
                bind(0, 0);
                dev.cmd_bind_descriptor_sets(cmd, avk::PipelineBindPoint::GRAPHICS, layout, 0, &sets[..1], &[]);
                let mut words = [0u32; 65];
                let slice = |words: &[u32; 65], n: usize| std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), 4 * n).to_vec();
                dev.cmd_push_constants(cmd, layout, S::ALL, 0, &slice(&words, 65));
                dev.cmd_write_timestamp2(cmd, all, queries, 0);
                for k in 0..DRAWS / each.calls_of.max(1) {
                    let odd = (k & 1) as usize;
                    if each.again || each.pixel || each.front {
                        bind(if each.front { odd } else { 0 }, if each.pixel { odd } else { 0 });
                    }
                    if each.push > 0 {
                        words[0] = k;
                        dev.cmd_push_constants(cmd, layout, S::ALL, 0, &slice(&words, each.push as usize));
                    }
                    if each.write {
                        dev.cmd_set_depth_write_enable(cmd, odd == 0);
                    }
                    if each.cull {
                        dev.cmd_set_cull_mode(cmd, if odd == 0 { avk::CullModeFlags::NONE } else { avk::CullModeFlags::BACK });
                    }
                    if each.bias {
                        dev.cmd_set_depth_bias(cmd, odd as f32, 0.0, 0.0);
                    }
                    if each.viewport {
                        dev.cmd_set_viewport_with_count(cmd, &view_port(1.0 - odd as f32 * 0.25));
                    }
                    if each.blend {
                        (state3.cmd_set_color_blend_enable_ext)(cmd, 0, 1, [odd as u32].as_ptr());
                    }
                    if each.sets {
                        dev.cmd_bind_descriptor_sets(cmd, avk::PipelineBindPoint::GRAPHICS, layout, 0, &sets[odd..odd + 1], &[]);
                    }
                    let n = each.calls_of.max(1);
                    let own_at = if each.moving { 16 * u64::from(k * n) } else { 0 };
                    let (buffer, at) = match (each.near, each.mesh) {
                        (true, false) => (near_buffer, own_at),
                        (true, true) => (near_buffer, 16 * u64::from(DRAWS) + own_at),
                        (false, false) => (args_buffer, 0),
                        (false, true) => (args_buffer, 16),
                    };
                    if each.counted {
                        let count_at = 32 * u64::from(DRAWS);
                        if each.mesh {
                            (meshes.cmd_draw_mesh_tasks_indirect_count_ext)(cmd, buffer, at, near_buffer, count_at, 1, 16);
                        } else {
                            dev.cmd_draw_indirect_count(cmd, buffer, at, near_buffer, count_at, 1, 16);
                        }
                        continue;
                    }
                    match (each.mesh, each.indirect) {
                        (false, false) => dev.cmd_draw(cmd, 3, 1, 0, 0),
                        (false, true) => dev.cmd_draw_indirect(cmd, buffer, at, n, 16),
                        (true, false) => (meshes.cmd_draw_mesh_tasks_ext)(cmd, 1, 1, 1),
                        (true, true) => (meshes.cmd_draw_mesh_tasks_indirect_ext)(cmd, buffer, at, n, 16),
                    }
                }
                dev.cmd_write_timestamp2(cmd, all, queries, 1);
                dev.cmd_end_rendering(cmd);
                Ok(())
            })
            .map_err(|why| why.to_string())?;
            let mut stamps = [0u64; 2];
            unsafe { dev.get_query_pool_results(queries, 0, &mut stamps, avk::QueryResultFlags::TYPE_64 | avk::QueryResultFlags::WAIT) }.map_err(fail("stamps"))?;
            best = best.min((stamps[1] - stamps[0]) as f64 * f64::from(ctx.properties.limits.timestamp_period) / f64::from(DRAWS));
        }
        Ok(best)
    };
    println!("  nanoseconds of the card for each of {DRAWS} draws       objects: vertex   mesh | pipelines: vertex   mesh");
    let base = Each { targets: 1, ..Each::default() };
    let rows = [
        ("nothing changes", base),
        ("nothing changes, 4 targets", Each { targets: 4, ..base }),
        ("programs said again, the same", Each { again: true, ..base }),
        ("constants, 4 bytes", Each { push: 1, ..base }),
        ("constants, 64 bytes", Each { push: 16, ..base }),
        ("constants, 260 bytes", Each { push: 65, ..base }),
        ("pixel program", Each { pixel: true, ..base }),
        ("first program", Each { front: true, ..base }),
        ("both programs", Each { front: true, pixel: true, ..base }),
        ("depth write", Each { write: true, ..base }),
        ("cull mode", Each { cull: true, ..base }),
        ("depth bias", Each { bias: true, ..base }),
        ("viewport", Each { viewport: true, ..base }),
        ("blending", Each { blend: true, ..base }),
        ("descriptor set", Each { sets: true, ..base }),
        ("indirect", Each { indirect: true, ..base }),
        ("indirect, constants 64", Each { indirect: true, push: 16, ..base }),
        ("indirect, constants 64, 4 targets", Each { indirect: true, push: 16, targets: 4, ..base }),
        ("indirect, 64, pixel program, 4 targets", Each { indirect: true, push: 16, pixel: true, targets: 4, ..base }),
        ("indirect, 64, both, cull, 4 targets", Each { indirect: true, push: 16, pixel: true, front: true, cull: true, targets: 4, ..base }),
        ("linked objects: pixel program", Each { linked: true, pixel: true, ..base }),
        ("linked objects: both", Each { linked: true, pixel: true, front: true, ..base }),
        ("linked, 64, both, cull, indirect near", Each { linked: true, indirect: true, near: true, moving: true, push: 16, pixel: true, front: true, cull: true, targets: 4, ..base }),
        ("unlinked, the same", Each { indirect: true, near: true, moving: true, push: 16, pixel: true, front: true, cull: true, targets: 4, ..base }),
        ("indirect, arguments on the card", Each { indirect: true, near: true, ..base }),
        ("the same, another place each", Each { indirect: true, near: true, moving: true, ..base }),
        ("indirect with a count of one", Each { indirect: true, near: true, moving: true, counted: true, ..base }),
        ("indirect, 10 a call", Each { indirect: true, near: true, moving: true, calls_of: 10, ..base }),
        ("indirect, 1000 a call", Each { indirect: true, near: true, moving: true, calls_of: 1000, ..base }),
    ];
    for (name, each) in rows {
        let mut line = format!("  {name:46}");
        for (pipelines, mesh) in [(false, false), (false, true), (true, false), (true, true)] {
            line += &match cost(Each { pipelines, mesh, ..each }) {
                Ok(ns) => format!(" {ns:9.0}"),
                Err(why) => format!(" {why}"),
            };
        }
        println!("{line}");
    }
    Ok(())
}
