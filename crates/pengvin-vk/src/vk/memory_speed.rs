//! (Test, `win-check --memory-speed`) How fast the card reads memory bound in different ways: does the big buffer over the
//! title's memory, bound in pages of 64 KiB, cost speed by itself? The program is `memory_speed.comp` beside this file.
use ash::vk::{self as avk, Handle};

use super::context::VkContext;

const PROGRAM: &[u32] = &include!("memory_speed.spv.inc");
const WHOLE: u64 = 1 << 30;
const GROUPS: u32 = 60_000;

pub fn check(ctx: &VkContext) -> Result<(), String> {
    // SAFETY: the context's own device, loaded through its own loader; what is made here is destroyed after the waits.
    unsafe { run(ctx) }
}

unsafe fn run(ctx: &VkContext) -> Result<(), String> {
    let get = ctx.inst.get_device_proc_addr;
    let mut load = |name: &std::ffi::CStr| unsafe { get(ctx.device, name.as_ptr()) }.map_or(std::ptr::null(), |f| f as *const std::ffi::c_void);
    let dev = unsafe { ash::Device::load_with(&mut load, avk::Device::from_raw(ctx.device as u64)) };
    let fail = |what: &'static str| move |why: avk::Result| format!("{what}: {why}");
    type Use = avk::BufferUsageFlags;
    type Is = avk::MemoryPropertyFlags;
    let usage = Use::STORAGE_BUFFER | Use::SHADER_DEVICE_ADDRESS | Use::TRANSFER_DST;
    let kinds = &ctx.memory_properties.memoryTypes[..ctx.memory_properties.memoryTypeCount as usize];
    let kind = |want: Is, not: Is| kinds.iter().position(|k| Is::from_raw(k.propertyFlags).contains(want) && !Is::from_raw(k.propertyFlags).intersects(not)).map(|k| k as u32);
    let memory = |kind: u32| {
        let mut flags = avk::MemoryAllocateFlagsInfo::default().flags(avk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let info = avk::MemoryAllocateInfo::default().allocation_size(WHOLE).memory_type_index(kind).push_next(&mut flags);
        unsafe { dev.allocate_memory(&info, None) }.map_err(fail("memory"))
    };
    let out = ctx.create_buffer(4096, Use::STORAGE_BUFFER.as_raw(), (Is::HOST_VISIBLE | Is::HOST_COHERENT).as_raw(), true).map_err(|why| why.to_string())?;
    let push = [avk::PushConstantRange { stage_flags: avk::ShaderStageFlags::COMPUTE, offset: 0, size: 24 }];
    let layout = unsafe { dev.create_pipeline_layout(&avk::PipelineLayoutCreateInfo::default().push_constant_ranges(&push), None) }.map_err(fail("layout"))?;
    let module = unsafe { dev.create_shader_module(&avk::ShaderModuleCreateInfo::default().code(PROGRAM), None) }.map_err(fail("module"))?;
    let stage = avk::PipelineShaderStageCreateInfo::default().stage(avk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
    let pipeline = unsafe { dev.create_compute_pipelines(avk::PipelineCache::null(), &[avk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None) }
        .map_err(|(_, why)| format!("pipeline: {why}"))?[0];
    let address = |buffer| unsafe { dev.get_buffer_device_address(&avk::BufferDeviceAddressInfo::default().buffer(buffer)) };
    let timed = |from: u64, window: u64, kind: u32| -> Result<f64, String> {
        let once = |groups: u32| {
            let start = std::time::Instant::now();
            ctx.submit_one_shot(ctx.graphics_queue(), |own| {
                let cmd = avk::CommandBuffer::from_raw(own as u64);
                let mut push = from.to_le_bytes().to_vec();
                push.extend(out.device_address.to_le_bytes());
                push.extend(((window / 16 - 1) as u32).to_le_bytes());
                push.extend(kind.to_le_bytes());
                unsafe {
                    dev.cmd_bind_pipeline(cmd, avk::PipelineBindPoint::COMPUTE, pipeline);
                    dev.cmd_push_constants(cmd, layout, avk::ShaderStageFlags::COMPUTE, 0, &push);
                    dev.cmd_dispatch(cmd, groups, 1, 1);
                }
                Ok(())
            })
            .map(|_| start.elapsed().as_secs_f64())
            .map_err(|why| why.to_string())
        };
        once(1000)?;
        let mut best = f64::MAX;
        for _ in 0..5 {
            best = best.min(once(GROUPS)? - once(1)?);
        }
        Ok(f64::from(GROUPS) * 64.0 * 16.0 / best / 1e9)
    };
    let told = |name: &str, from: u64, windows: &[u64]| -> Result<(), String> {
        let mut line = format!("  {name:46}");
        for &window in windows {
            for kind in 0..3 {
                line += &format!(" {:7.2}", timed(from, window, kind)?);
            }
            line += "  |";
        }
        println!("{line}");
        Ok(())
    };
    if ctx.extensions.gpa {
        let from = ctx.create_buffer(32 << 20, usage.as_raw(), Is::DEVICE_LOCAL.as_raw(), true).map_err(|why| why.to_string())?;
        return super::counter_check::check(ctx, |own| {
            let cmd = avk::CommandBuffer::from_raw(own as u64);
            let mut push = from.device_address.to_le_bytes().to_vec();
            push.extend(out.device_address.to_le_bytes());
            push.extend(((32u32 << 20) / 16 - 1).to_le_bytes());
            push.extend(0u32.to_le_bytes());
            unsafe {
                dev.cmd_bind_pipeline(cmd, avk::PipelineBindPoint::COMPUTE, pipeline);
                dev.cmd_push_constants(cmd, layout, avk::ShaderStageFlags::COMPUTE, 0, &push);
                dev.cmd_dispatch(cmd, GROUPS, 1, 1);
            }
        });
    }
    println!("  billions of 16-byte reads a second             256 KiB (fits the cache): anywhere, in groups, in a row | 2 MiB | 32 MiB | 1 GiB");
    let whole = |flags| avk::BufferCreateInfo::default().size(WHOLE).usage(usage).flags(flags);
    let plain = [
        ("ordinary buffer, card memory", kind(Is::DEVICE_LOCAL, Is::HOST_VISIBLE)),
        ("ordinary buffer, card memory the CPU sees", kind(Is::DEVICE_LOCAL | Is::HOST_VISIBLE, Is::empty())),
        ("ordinary buffer, RAM", kind(Is::HOST_VISIBLE | Is::HOST_CACHED, Is::DEVICE_LOCAL)),
    ];
    for (name, kind) in plain {
        let Some(kind) = kind else { continue };
        let buffer = unsafe { dev.create_buffer(&whole(avk::BufferCreateFlags::empty()), None) }.map_err(fail("buffer"))?;
        let held = memory(kind)?;
        unsafe { dev.bind_buffer_memory(buffer, held, 0) }.map_err(fail("bind"))?;
        told(name, address(buffer), &[256 << 10, 2 << 20, 32 << 20, WHOLE])?;
        unsafe {
            dev.destroy_buffer(buffer, None);
            dev.free_memory(held, None);
        }
    }
    type Flag = avk::BufferCreateFlags;
    // `again`: bound first in pages of 64 KiB, then once more in pieces of `page`; `off`: the memory's own place is odd by so much.
    // `host`: RAM bound in the same buffer: 1 everywhere first, then the card's memory over it; 2 left in four pieces of 2 MiB
    // of 512; 3 left in one page of 64 KiB of every 2 MiB; 4 everywhere first, unbound, then the card's.
    for (name, page, mixed, kind, again, off, host) in [
        ("sparse, all at once", WHOLE, false, plain[0].1, false, 0, 0),
        ("sparse, 2 MiB, card memory the CPU sees", 2 << 20, true, plain[1].1, false, 0, 0),
        ("sparse, 64 KiB, in order", 64 << 10, false, plain[0].1, false, 0, 0),
        ("sparse, 64 KiB, mixed", 64 << 10, true, plain[0].1, false, 0, 0),
        ("sparse, 128 KiB, mixed", 128 << 10, true, plain[0].1, false, 0, 0),
        ("sparse, 256 KiB, mixed", 256 << 10, true, plain[0].1, false, 0, 0),
        ("sparse, 512 KiB, mixed", 512 << 10, true, plain[0].1, false, 0, 0),
        ("sparse, 1 MiB, mixed", 1 << 20, true, plain[0].1, false, 0, 0),
        ("sparse, 2 MiB, mixed", 2 << 20, true, plain[0].1, false, 0, 0),
        ("sparse, 2 MiB, mixed, over 64 KiB ones", 2 << 20, true, plain[0].1, true, 0, 0),
        ("sparse, 2 MiB, mixed, memory odd by 64 KiB", 2 << 20, true, plain[0].1, false, 64 << 10, 0),
        ("sparse, 2 MiB, mixed, memory odd by 1 MiB", 2 << 20, true, plain[0].1, false, 1 << 20, 0),
        ("sparse, 2 MiB, over RAM", 2 << 20, true, plain[0].1, false, 0, 1),
        ("sparse, 2 MiB, RAM unbound before", 2 << 20, true, plain[0].1, false, 0, 4),
        ("sparse, 2 MiB, 4 of 512 RAM (3.3 fair)", 2 << 20, true, plain[0].1, false, 0, 2),
        ("sparse, 2 MiB, 64 KiB of each RAM (1.9 fair)", 2 << 20, true, plain[0].1, false, 0, 3),
        ("sparse, RAM in 2 MiB", 2 << 20, true, plain[2].1, false, 0, 0),
        ("sparse, RAM in 64 KiB", 64 << 10, true, plain[2].1, false, 0, 0),
    ] {
        let Some(kind) = kind else { continue };
        let flags = Flag::SPARSE_BINDING | Flag::SPARSE_RESIDENCY | Flag::SPARSE_ALIASED;
        let buffer = unsafe { dev.create_buffer(&whole(flags), None) }.map_err(fail("sparse buffer"))?;
        let held = memory(kind)?;
        let count = WHOLE / page;
        // An odd factor takes each page to another one, all of them once.
        let binds: Vec<_> = (0..count)
            .filter_map(|k| {
                let from = if mixed { k * 0x9e35 % count * page } else { k * page } + off;
                (from + page <= WHOLE).then(|| avk::SparseMemoryBind::default().resource_offset(k * page).size(page).memory(held).memory_offset(from))
            })
            .collect();
        let small: Vec<_> = binds
            .iter()
            .flat_map(|b| (0..b.size >> 16).map(|k| avk::SparseMemoryBind::default().resource_offset(b.resource_offset + (k << 16)).size(1 << 16).memory(held).memory_offset(b.memory_offset + (k << 16))))
            .collect();
        let ram = if host == 0 { avk::DeviceMemory::null() } else { memory(plain[2].1.ok_or("no RAM type")?)? };
        let shown = |from: u64, size: u64, memory| avk::SparseMemoryBind::default().resource_offset(from).size(size).memory(memory).memory_offset(if memory == avk::DeviceMemory::null() { 0 } else { from });
        let all: Vec<_> = (0..count).map(|k| shown(k * page, page, ram)).collect();
        let none: Vec<_> = (0..count).map(|k| shown(k * page, page, avk::DeviceMemory::null())).collect();
        let few: Vec<_> = (0..4).map(|k| shown((k * 128 + 5) * page, page, ram)).collect();
        let each: Vec<_> = (0..count).map(|k| shown(k * page + (7 << 16), 1 << 16, ram)).collect();
        for binds in match host {
            1 => vec![&all, &binds],
            2 => vec![&binds, &few],
            3 => vec![&binds, &each],
            4 => vec![&all, &none, &binds],
            _ if again => vec![&small, &binds],
            _ => vec![&binds],
        } {
            let of = [avk::SparseBufferMemoryBindInfo::default().buffer(buffer).binds(binds)];
            let queue = ctx.graphics_queue().lock();
            let queue = avk::Queue::from_raw(*queue as u64);
            unsafe { dev.queue_bind_sparse(queue, &[avk::BindSparseInfo::default().buffer_binds(&of)], avk::Fence::null()) }.map_err(fail("vkQueueBindSparse"))?;
            unsafe { dev.queue_wait_idle(queue) }.map_err(fail("wait"))?;
        }
        told(name, address(buffer), &[256 << 10, 2 << 20, 32 << 20, WHOLE])?;
        unsafe {
            dev.destroy_buffer(buffer, None);
            dev.free_memory(held, None);
            dev.free_memory(ram, None);
        }
    }
    // Far more than the card's address lookups can keep: does it matter how large the mapped pages are?
    if let Some(kind) = plain[0].1 {
        let flags = Flag::SPARSE_BINDING | Flag::SPARSE_RESIDENCY | Flag::SPARSE_ALIASED;
        let buffer = unsafe { dev.create_buffer(&whole(flags).size(8 * WHOLE), None) }.map_err(fail("8 GiB of addresses"))?;
        let held = (0..8).map(|_| memory(kind)).collect::<Result<Vec<_>, _>>()?;
        let binds: Vec<_> = held.iter().enumerate().map(|(k, m)| avk::SparseMemoryBind::default().resource_offset(k as u64 * WHOLE).size(WHOLE).memory(*m)).collect();
        {
            let of = [avk::SparseBufferMemoryBindInfo::default().buffer(buffer).binds(&binds)];
            let queue = ctx.graphics_queue().lock();
            let queue = avk::Queue::from_raw(*queue as u64);
            unsafe { dev.queue_bind_sparse(queue, &[avk::BindSparseInfo::default().buffer_binds(&of)], avk::Fence::null()) }.map_err(fail("vkQueueBindSparse"))?;
            unsafe { dev.queue_wait_idle(queue) }.map_err(fail("wait"))?;
        }
        println!("  billions of 16-byte reads a second             1 GiB: anywhere, in groups, in a row | 2 GiB | 4 GiB | 8 GiB");
        told("sparse, 8 GiB in pieces of 1 GiB", address(buffer), &[WHOLE, 2 * WHOLE, 4 * WHOLE, 8 * WHOLE])?;
        unsafe {
            dev.destroy_buffer(buffer, None);
            held.into_iter().for_each(|m| dev.free_memory(m, None));
        }
    }
    unsafe {
        dev.destroy_pipeline(pipeline, None);
        dev.destroy_shader_module(module, None);
        dev.destroy_pipeline_layout(layout, None);
    }
    Ok(())
}
