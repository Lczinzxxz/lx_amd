//! (Test, `win-check --picture-speed`) What the state (layout) and the allowed uses of a picture cost when it is drawn into:
//! we keep every picture in `GENERAL`, as PengVIn does on Mesa, and AMD's own driver does not promise that this is free.
use ash::vk::{self as avk, Handle};

use super::context::VkContext;

const VERTEX: &[u32] = &include!("picture_speed.vert.spv.inc");
const PIXEL: &[u32] = &include!("picture_speed.frag.spv.inc");
const SIDE: u32 = 4096;
const LAYERS: u32 = 1000;

pub fn check(ctx: &VkContext) -> Result<(), String> {
    // SAFETY: the context's own device, loaded through its own loader; what is made here is destroyed after the waits.
    unsafe { run(ctx) }
}

unsafe fn run(ctx: &VkContext) -> Result<(), String> {
    let get = ctx.inst.get_device_proc_addr;
    let mut load = |name: &std::ffi::CStr| unsafe { get(ctx.device, name.as_ptr()) }.map_or(std::ptr::null(), |f| f as *const std::ffi::c_void);
    let dev = unsafe { ash::Device::load_with(&mut load, avk::Device::from_raw(ctx.device as u64)) };
    let fail = |what: &'static str| move |why: avk::Result| format!("{what}: {why}");
    type U = avk::ImageUsageFlags;
    type L = avk::ImageLayout;
    type F = avk::ImageCreateFlags;
    let module = |code| unsafe { dev.create_shader_module(&avk::ShaderModuleCreateInfo::default().code(code), None) }.map_err(fail("module"));
    let (vertex, pixel) = (module(VERTEX)?, module(PIXEL)?);
    let push = [avk::PushConstantRange { stage_flags: avk::ShaderStageFlags::VERTEX, offset: 0, size: 8 }];
    let layout = unsafe { dev.create_pipeline_layout(&avk::PipelineLayoutCreateInfo::default().push_constant_ranges(&push), None) }.map_err(fail("layout"))?;
    let shared = ctx.stamp_families().iter().copied().collect::<std::collections::BTreeSet<u32>>().into_iter().collect::<Vec<_>>();
    println!("  billions of pixels a second, {SIDE}x{SIDE}, {LAYERS} layers    in GENERAL | in the state made for it");
    let depth = U::DEPTH_STENCIL_ATTACHMENT | U::SAMPLED | U::TRANSFER_SRC | U::TRANSFER_DST;
    let colour = U::COLOR_ATTACHMENT | U::SAMPLED | U::TRANSFER_SRC | U::TRANSFER_DST;
    let (d32, d16, rgba, half) = (avk::Format::D32_SFLOAT_S8_UINT, avk::Format::D16_UNORM, avk::Format::R8G8B8A8_UNORM, avk::Format::R16G16B16A16_SFLOAT);
    let mutable = F::MUTABLE_FORMAT;
    // `hidden`: every layer lies behind the first and is thrown away.
    for (name, format, usage, flags, all_queues, hidden) in [
        ("depth D32S8, hidden layers", d32, depth, F::empty(), 0, true),
        ("depth D32S8, hidden, all queues", d32, depth, F::empty(), 1, true),
        ("depth D32S8, hidden, graphics and compute", d32, depth, F::empty(), 2, true),
        ("depth D32S8, hidden, graphics and transfer", d32, depth, F::empty(), 3, true),
        ("depth D16, hidden layers", d16, depth, F::empty(), 0, true),
        ("depth D16, hidden, all queues", d16, depth, F::empty(), 1, true),
        ("depth D16, seen layers", d16, depth, F::empty(), 0, false),
        ("depth D16, seen, all queues", d16, depth, F::empty(), 1, false),
        ("colour RGBA8", rgba, colour, F::empty(), 0, false),
        ("colour RGBA8, all queues", rgba, colour, F::empty(), 1, false),
        ("colour RGBA8, written by programs", rgba, colour | U::STORAGE, F::empty(), 0, false),
        ("colour RGBA8, other formats", rgba, colour, mutable, 0, false),
        ("colour RGBA8, all three", rgba, colour | U::STORAGE, mutable, 1, false),
        ("colour RGBA16F", half, colour, F::empty(), 0, false),
        ("colour RGBA16F, all three", half, colour | U::STORAGE, mutable, 1, false),
    ] {
        let is_depth = usage.contains(U::DEPTH_STENCIL_ATTACHMENT);
        let mut info = avk::ImageCreateInfo::default()
            .image_type(avk::ImageType::TYPE_2D)
            .format(format)
            .extent(avk::Extent3D { width: SIDE, height: SIDE, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(avk::SampleCountFlags::TYPE_1)
            .usage(usage)
            .flags(flags);
        let [graphics, compute, transfer] = ctx.stamp_families();
        let some = match all_queues {
            0 => vec![],
            1 => shared.clone(),
            2 => vec![graphics, compute],
            _ => vec![graphics, transfer],
        };
        if some.len() > 1 && some[0] != some[1] {
            info = info.sharing_mode(avk::SharingMode::CONCURRENT).queue_family_indices(&some);
        }
        let image = unsafe { dev.create_image(&info, None) }.map_err(fail("image"))?;
        let needs = unsafe { dev.get_image_memory_requirements(image) };
        let kind = ctx.find_memory_type(needs.memory_type_bits, avk::MemoryPropertyFlags::DEVICE_LOCAL.as_raw(), 0).ok_or("no card memory")?;
        let mut own = avk::MemoryDedicatedAllocateInfo::default().image(image);
        let memory = unsafe { dev.allocate_memory(&avk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(kind as u32).push_next(&mut own), None) }
            .map_err(fail("memory"))?;
        unsafe { dev.bind_image_memory(image, memory, 0) }.map_err(fail("bind"))?;
        let aspect = match format {
            f if f == d32 => avk::ImageAspectFlags::DEPTH | avk::ImageAspectFlags::STENCIL,
            f if f == d16 => avk::ImageAspectFlags::DEPTH,
            _ => avk::ImageAspectFlags::COLOR,
        };
        let range = avk::ImageSubresourceRange { aspect_mask: aspect, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
        let view = unsafe { dev.create_image_view(&avk::ImageViewCreateInfo::default().image(image).view_type(avk::ImageViewType::TYPE_2D).format(format).subresource_range(range), None) }
            .map_err(fail("view"))?;

        let stage = |stage, module| avk::PipelineShaderStageCreateInfo::default().stage(stage).module(module).name(c"main");
        let stages = [stage(avk::ShaderStageFlags::VERTEX, vertex), stage(avk::ShaderStageFlags::FRAGMENT, pixel)];
        let formats = [format];
        let mut rendering = avk::PipelineRenderingCreateInfo::default();
        if is_depth {
            rendering = rendering.depth_attachment_format(format);
            if format == d32 {
                rendering = rendering.stencil_attachment_format(format);
            }
        } else {
            rendering = rendering.color_attachment_formats(&formats);
        }
        let area = avk::Rect2D { offset: avk::Offset2D::default(), extent: avk::Extent2D { width: SIDE, height: SIDE } };
        let (viewports, scissors) = ([avk::Viewport { x: 0.0, y: 0.0, width: SIDE as f32, height: SIDE as f32, min_depth: 0.0, max_depth: 1.0 }], [area]);
        let blend = [avk::PipelineColorBlendAttachmentState::default().color_write_mask(avk::ColorComponentFlags::RGBA)];
        let inputs = avk::PipelineVertexInputStateCreateInfo::default();
        let assembly = avk::PipelineInputAssemblyStateCreateInfo::default().topology(avk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = avk::PipelineViewportStateCreateInfo::default().viewports(&viewports).scissors(&scissors);
        let raster = avk::PipelineRasterizationStateCreateInfo::default().line_width(1.0);
        let samples = avk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(avk::SampleCountFlags::TYPE_1);
        let test = avk::PipelineDepthStencilStateCreateInfo::default().depth_test_enable(is_depth).depth_write_enable(is_depth).depth_compare_op(avk::CompareOp::LESS);
        let blending = avk::PipelineColorBlendStateCreateInfo::default().attachments(if is_depth { &[] } else { &blend });
        let made = avk::GraphicsPipelineCreateInfo::default()
            .push_next(&mut rendering)
            .stages(if is_depth { &stages[..1] } else { &stages })
            .vertex_input_state(&inputs)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .depth_stencil_state(&test)
            .color_blend_state(&blending)
            .layout(layout);
        let pipeline = unsafe { dev.create_graphics_pipelines(avk::PipelineCache::null(), &[made], None) }.map_err(|(_, why)| format!("pipeline: {why}"))?[0];

        let mut line = format!("  {name:46}");
        for state in [L::GENERAL, if is_depth { L::DEPTH_STENCIL_ATTACHMENT_OPTIMAL } else { L::COLOR_ATTACHMENT_OPTIMAL }] {
            let once = |count: u32| {
                let start = std::time::Instant::now();
                ctx.submit_one_shot(ctx.graphics_queue(), |own| {
                    let cmd = avk::CommandBuffer::from_raw(own as u64);
                    let all = avk::PipelineStageFlags2::ALL_COMMANDS;
                    let any = avk::AccessFlags2::MEMORY_READ | avk::AccessFlags2::MEMORY_WRITE;
                    let to = [avk::ImageMemoryBarrier2::default()
                        .image(image).subresource_range(range).old_layout(L::UNDEFINED).new_layout(state)
                        .src_stage_mask(all).dst_stage_mask(all).src_access_mask(any).dst_access_mask(any)
                        .src_queue_family_index(avk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(avk::QUEUE_FAMILY_IGNORED)];
                    let clear = avk::ClearValue { depth_stencil: avk::ClearDepthStencilValue { depth: 1.0, stencil: 0 } };
                    let at = avk::RenderingAttachmentInfo::default().image_view(view).image_layout(state).load_op(avk::AttachmentLoadOp::CLEAR)
                        .store_op(avk::AttachmentStoreOp::STORE).clear_value(clear);
                    let ats = [at];
                    let mut into = avk::RenderingInfo::default().render_area(area).layer_count(1);
                    if is_depth {
                        into = into.depth_attachment(&at);
                        if format == d32 {
                            into = into.stencil_attachment(&at);
                        }
                    } else {
                        into = into.color_attachments(&ats);
                    }
                    // Hidden: the first at 0.1, the others behind it. Seen: each a little nearer than the last.
                    let push: [f32; 2] = if hidden { [0.1, 0.8 / LAYERS as f32] } else { [0.9, -0.8 / LAYERS as f32] };
                    unsafe {
                        dev.cmd_pipeline_barrier2(cmd, &avk::DependencyInfo::default().image_memory_barriers(&to));
                        dev.cmd_begin_rendering(cmd, &into);
                        dev.cmd_bind_pipeline(cmd, avk::PipelineBindPoint::GRAPHICS, pipeline);
                        dev.cmd_push_constants(cmd, layout, avk::ShaderStageFlags::VERTEX, 0, std::slice::from_raw_parts(push.as_ptr().cast(), 8));
                        dev.cmd_draw(cmd, 3, count, 0, 0);
                        dev.cmd_end_rendering(cmd);
                    }
                    Ok(())
                })
                .map(|_| start.elapsed().as_secs_f64())
                .map_err(|why| why.to_string())
            };
            once(8)?;
            let mut best = f64::MAX;
            for _ in 0..5 {
                best = best.min(once(LAYERS)? - once(1)?);
            }
            line += &format!(" {:9.1}", f64::from(SIDE) * f64::from(SIDE) * f64::from(LAYERS - 1) / best / 1e9);
        }
        println!("{line}");
        unsafe {
            dev.destroy_pipeline(pipeline, None);
            dev.destroy_image_view(view, None);
            dev.destroy_image(image, None);
            dev.free_memory(memory, None);
        }
    }
    unsafe {
        dev.destroy_shader_module(vertex, None);
        dev.destroy_shader_module(pixel, None);
        dev.destroy_pipeline_layout(layout, None);
    }
    Ok(())
}
