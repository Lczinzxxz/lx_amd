//! VK_KHR_device_address_commands' commands by the buffer over each address, for drivers without
//! them (AMD's and Intel's on Windows). Shaders use the addresses as ever.
//! AMD's 26.12.1 has the extension, but its six indirect draws by address know nothing of bound
//! shader objects and crash (`objects_lost`): those six go by buffer there too.
// From k7Ysh5A41's Windows port.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::vk::{VkContext, host::Refusal};

type Index = unsafe extern "system" fn(VkCommandBuffer, VkBuffer, u64, u32);
type Draw = unsafe extern "system" fn(VkCommandBuffer, VkBuffer, u64, u32, u32);
type Count = unsafe extern "system" fn(VkCommandBuffer, VkBuffer, u64, VkBuffer, u64, u32, u32);
type Dispatch = unsafe extern "system" fn(VkCommandBuffer, VkBuffer, u64);

enum Marker {
    Sync2(unsafe extern "system" fn(VkCommandBuffer, u64, VkBuffer, u64, u32)),
    Original(unsafe extern "system" fn(VkCommandBuffer, u32, VkBuffer, u64, u32)),
}

struct Commands {
    bind: Index,
    draw: [Option<Draw>; 3],
    count: [Option<Count>; 3],
    dispatch: Dispatch,
    marker: Option<Marker>,
}

static COMMANDS: OnceLock<Commands> = OnceLock::new();

/// Finds the commands the ones below are made of.
pub(super) fn load(device: VkDevice, proc: PFN_vkGetDeviceProcAddr, label: &str, draws_only: bool) -> Result<(), Refusal> {
    macro_rules! require {
        ($name:literal => $provider:literal) => {
            unsafe { load_device_fn(proc, device, $name) }.ok_or_else(|| Refusal::NoEntry {
                device: label.to_owned(),
                entry: $name,
                provider: $provider,
            })?
        };
    }
    let commands = Commands {
        bind: require!(c"vkCmdBindIndexBuffer" => "Vulkan 1.0"),
        draw: [
            Some(require!(c"vkCmdDrawIndirect" => "Vulkan 1.0")),
            Some(require!(c"vkCmdDrawIndexedIndirect" => "Vulkan 1.0")),
            unsafe { load_device_fn(proc, device, c"vkCmdDrawMeshTasksIndirectEXT") },
        ],
        count: [
            Some(require!(c"vkCmdDrawIndirectCount" => "Vulkan 1.2")),
            Some(require!(c"vkCmdDrawIndexedIndirectCount" => "Vulkan 1.2")),
            unsafe { load_device_fn(proc, device, c"vkCmdDrawMeshTasksIndirectCountEXT") },
        ],
        dispatch: require!(c"vkCmdDispatchIndirect" => "Vulkan 1.0"),
        marker: unsafe { load_device_fn(proc, device, c"vkCmdWriteBufferMarker2AMD") }
            .map(Marker::Sync2)
            .or_else(|| unsafe { load_device_fn(proc, device, c"vkCmdWriteBufferMarkerAMD") }.map(Marker::Original)),
    };
    if COMMANDS.set(commands).is_ok() {
        tracing::info!(draws_only, "commands by address: addresses are looked up among the buffers");
    }
    Ok(())
}

fn record(label: &'static str, f: impl FnOnce(&VkContext, &Commands) -> Option<()>) {
    if let Ok(ctx) = VkContext::global()
        && let Some(commands) = COMMANDS.get()
        && f(ctx, commands).is_some()
    {
        return;
    }
    static LOST: AtomicU64 = AtomicU64::new(0);
    let lost = LOST.fetch_add(1, Ordering::Relaxed) + 1;
    if lost.is_power_of_two() {
        tracing::error!(command = label, lost, "no buffer for the command's address: it is left out");
    }
}

fn part(vk: &VkContext, address: u64, done: u64) -> Option<(VkBuffer, u64, u64)> {
    let hit = vk.buffer_at(address, done);
    if hit.is_none() {
        tracing::debug!("no buffer at the card's address {address:#x} + {done:#x}");
    }
    hit
}

fn single(vk: &VkContext, address: u64, len: u64) -> Option<(VkBuffer, u64)> {
    let (buffer, offset, available) = part(vk, address, 0)?;
    if len > available || len == 0 {
        tracing::error!(address, len, available, "Vulkan operation requires one contiguous buffer");
        return None;
    }
    Some((buffer, offset))
}

pub(super) unsafe extern "system" fn cmd_bind_index_buffer3(cmd: VkCommandBuffer, info: *const VkBindIndexBuffer3Info) {
    record("bind index", |vk, core| {
        let i = unsafe { &*info };
        let (b, off) = single(vk, i.range.address, i.range.size)?;
        if let Some(bind) = vk.dev.cmd_bind_index_buffer2_khr {
            unsafe { bind(cmd, b, off, i.range.size, i.indexType) };
        } else {
            unsafe { (core.bind)(cmd, b, off, i.indexType) };
        }
        Some(())
    });
}

macro_rules! indirect {
    ($draw:ident, $count:ident, $index:literal) => {
        pub(super) unsafe extern "system" fn $draw(cmd: VkCommandBuffer, info: *const VkDrawIndirect2Info) {
            record(stringify!($draw), |vk, core| {
                let i = unsafe { &*info };
                if i.drawCount == 0 { return Some(()); }
                let (b, off) = single(vk, i.range.address, i.range.size)?;
                let stride = u32::try_from(i.range.stride).ok()?;
                unsafe { (core.draw[$index]?)(cmd, b, off, i.drawCount, stride) };
                Some(())
            });
        }

        pub(super) unsafe extern "system" fn $count(cmd: VkCommandBuffer, info: *const VkDrawIndirectCount2Info) {
            record(stringify!($count), |vk, core| {
                let i = unsafe { &*info };
                if i.maxDrawCount == 0 { return Some(()); }
                let (b, off) = single(vk, i.range.address, i.range.size)?;
                let (n, at) = single(vk, i.countRange.address, 4)?;
                let stride = u32::try_from(i.range.stride).ok()?;
                unsafe { (core.count[$index]?)(cmd, b, off, n, at, i.maxDrawCount, stride) };
                Some(())
            });
        }
    };
}
indirect!(cmd_draw_indirect2, cmd_draw_indirect_count2, 0);
indirect!(cmd_draw_indexed_indirect2, cmd_draw_indexed_indirect_count2, 1);
indirect!(cmd_draw_mesh_tasks_indirect2, cmd_draw_mesh_tasks_indirect_count2, 2);

pub(super) unsafe extern "system" fn cmd_dispatch_indirect2(cmd: VkCommandBuffer, info: *const VkDispatchIndirect2Info) {
    record("dispatch indirect", |vk, core| {
        let (b, off) = single(vk, unsafe { (*info).range.address }, 12)?;
        unsafe { (core.dispatch)(cmd, b, off) };
        Some(())
    });
}

pub(super) unsafe extern "system" fn cmd_copy_memory(cmd: VkCommandBuffer, info: *const VkCopyDeviceMemoryInfo) {
    record("copy buffer", |vk, _| {
        let i = unsafe { &*info };
        for k in 0..i.regionCount {
            let r = unsafe { &*i.regions.add(k as usize) };
            if r.src.size != r.dst.size { return None; }
            let mut done = 0;
            while done < r.src.size {
                let (src, src_offset, a) = part(vk, r.src.address, done)?;
                let (dst, dst_offset, b) = part(vk, r.dst.address, done)?;
                let size = (r.src.size - done).min(a).min(b);
                let copy = VkBufferCopy { srcOffset: src_offset, dstOffset: dst_offset, size };
                unsafe { (vk.dev.cmd_copy_buffer)(cmd, src, dst, 1, &copy) };
                done += size;
            }
        }
        Some(())
    });
}

fn image_copy(cmd: VkCommandBuffer, i: &VkCopyDeviceMemoryImageInfo, upload: bool) {
    record("buffer/image copy", |vk, _| {
        for k in 0..i.regionCount {
            let r = unsafe { &*i.regions.add(k as usize) };
            let (buffer, offset) = single(vk, r.range.address, r.range.size)?;
            let region = VkBufferImageCopy2 {
                sType: VK_STRUCTURE_TYPE_BUFFER_IMAGE_COPY_2,
                pNext: None,
                bufferOffset: offset,
                bufferRowLength: r.rowLength,
                bufferImageHeight: r.imageHeight,
                imageSubresource: r.subresource,
                imageOffset: r.offset,
                imageExtent: r.extent,
            };
            if upload {
                let info = VkCopyBufferToImageInfo2 {
                    sType: VK_STRUCTURE_TYPE_COPY_BUFFER_TO_IMAGE_INFO_2,
                    pNext: std::ptr::null(),
                    srcBuffer: buffer,
                    dstImage: i.image,
                    dstImageLayout: r.layout,
                    regionCount: 1,
                    pRegions: &region,
                };
                unsafe { (vk.dev.cmd_copy_buffer_to_image2)(cmd, &info) };
            } else {
                let info = VkCopyImageToBufferInfo2 {
                    sType: VK_STRUCTURE_TYPE_COPY_IMAGE_TO_BUFFER_INFO_2,
                    pNext: std::ptr::null(),
                    srcImage: i.image,
                    srcImageLayout: r.layout,
                    dstBuffer: buffer,
                    regionCount: 1,
                    pRegions: &region,
                };
                unsafe { (vk.dev.cmd_copy_image_to_buffer2)(cmd, &info) };
            }
        }
        Some(())
    });
}

pub(super) unsafe extern "system" fn cmd_copy_memory_to_image(cmd: VkCommandBuffer, info: *const VkCopyDeviceMemoryImageInfo) {
    image_copy(cmd, unsafe { &*info }, true)
}

pub(super) unsafe extern "system" fn cmd_copy_image_to_memory(cmd: VkCommandBuffer, info: *const VkCopyDeviceMemoryImageInfo) {
    image_copy(cmd, unsafe { &*info }, false)
}

pub(super) unsafe extern "system" fn cmd_update_memory(cmd: VkCommandBuffer, dst: *const VkDeviceAddressRange, _: u32, bytes: u64, data: *const c_void) {
    record("update buffer", |vk, _| {
        let r = unsafe { &*dst };
        if bytes > r.size || bytes % 4 != 0 { return None; }
        let mut done = 0;
        while done < bytes {
            let (b, off, available) = part(vk, r.address, done)?;
            let n = (bytes - done).min(available).min(65536);
            if (off | n) % 4 != 0 { return None; }
            unsafe { (vk.dev.cmd_update_buffer)(cmd, b, off, n, data.cast::<u8>().add(done as usize).cast()) };
            done += n;
        }
        Some(())
    });
}

pub(super) unsafe extern "system" fn cmd_fill_memory(cmd: VkCommandBuffer, dst: *const VkDeviceAddressRange, _: u32, value: u32) {
    record("fill buffer", |vk, _| {
        let r = unsafe { &*dst };
        let mut done = 0;
        while done < r.size {
            let (b, off, available) = part(vk, r.address, done)?;
            let n = (r.size - done).min(available);
            if (off | n) % 4 != 0 { return None; }
            unsafe { (vk.dev.cmd_fill_buffer)(cmd, b, off, n, value) };
            done += n;
        }
        Some(())
    });
}

pub(super) unsafe extern "system" fn cmd_write_marker(cmd: VkCommandBuffer, info: *const VkMemoryMarkerInfo) {
    record("write marker", |vk, core| {
        let i = unsafe { &*info };
        let (b, off) = single(vk, i.dst.address, 4)?;
        // Our marker sites use TOP_OF_PIPE or ALL_COMMANDS, both of
        // which have identical bit values in the original stage masks.
        match core.marker.as_ref()? {
            Marker::Sync2(write) => unsafe { write(cmd, i.stage, b, off, i.marker) },
            Marker::Original(write) => {
                let stage = u32::try_from(i.stage).ok()?;
                unsafe { write(cmd, stage, b, off, i.marker) };
            }
        }
        Some(())
    });
}

pub(super) unsafe extern "system" fn cmd_copy_query_results(cmd: VkCommandBuffer, pool: VkQueryPool, first: u32, count: u32,
    dst: *const VkStridedDeviceAddressRange, _: u32, flags: u32) {
    record("copy query results", |vk, _| {
        let r = unsafe { &*dst };
        if count == 0 { return Some(()); }
        let (b, off) = single(vk, r.address, r.size)?;
        unsafe { (vk.dev.cmd_copy_query_pool_results)(cmd, pool, first, count, b, off, r.stride, flags) };
        Some(())
    });
}
