use std::ffi::c_void;
use std::sync::OnceLock;

use pengvin_probe::facts::{MemoryOp, MemoryOperation, SparseRange};
use pengvin_probe::raw_ns;

use crate::vk::ffi::*;

macro_rules! intercept {
    ($($name:literal => $slot:ident: $ty:ty = $hook:ident),* $(,)?) => {
        $(static $slot: OnceLock<$ty> = OnceLock::new();)*
        pub(crate) fn hook(name: &str, target: usize) -> usize {
            match name {
                $($name => {
                    // SAFETY: the proc name specifies the Vulkan ABI. Preserve the existing
                    // stamp hook for vkCreateImage and vkDestroyImage (queries::detail).
                    let original = $slot.get_or_init(|| unsafe { std::mem::transmute::<usize, $ty>(target) });
                    let wrapper: $ty = $hook;
                    if *original as usize == target { wrapper as usize } else { target }
                })*
                _ => target,
            }
        }
    };
}

intercept! {
    "vkAllocateMemory" => ALLOCATE: PFN_vkAllocateMemory = allocate,
    "vkFreeMemory" => FREE: PFN_vkFreeMemory = free,
    "vkCreateBuffer" => BUFFER: PFN_vkCreateBuffer = buffer,
    "vkCreateImage" => IMAGE: PFN_vkCreateImage = image,
    "vkDestroyBuffer" => DROP_BUFFER: PFN_vkDestroyBuffer = drop_buffer,
    "vkDestroyImage" => DROP_IMAGE: PFN_vkDestroyImage = drop_image,
    "vkBindBufferMemory" => BIND_BUFFER: PFN_vkBindBufferMemory = bind_buffer,
    "vkBindImageMemory" => BIND_IMAGE: PFN_vkBindImageMemory = bind_image,
}

fn call(operation: MemoryOp, began: u64, result: VkResult) -> MemoryOperation {
    MemoryOperation {
        operation,
        began,
        ended: raw_ns(),
        result,
        resource: 0,
        memory: 0,
        offset: 0,
        bytes: 0,
        memory_type: 0,
        usage: 0,
        format: 0,
        width: 0,
        height: 0,
        depth: 0,
        batch: 0,
        site: 0,
        submit: 0,
    }
}

unsafe extern "system" fn allocate(
    device: VkDevice,
    info: *const VkMemoryAllocateInfo,
    alloc: *const c_void,
    out: *mut VkDeviceMemory,
) -> VkResult {
    let began = raw_ns();
    let result = unsafe { ALLOCATE.get().unwrap()(device, info, alloc, out) };
    let mut op = call(MemoryOp::Allocate, began, result);
    let info = unsafe { &*info };
    op.site = crate::footprint::allocation_site();
    op.bytes = info.allocationSize;
    op.memory_type = info.memoryTypeIndex;
    if result == VK_SUCCESS {
        op.memory = unsafe { *out };
    }
    let _cost = pengvin_probe::tally!("profiler: memory records");
    op.emit();
    result
}

unsafe extern "system" fn buffer(
    device: VkDevice,
    info: *const VkBufferCreateInfo,
    alloc: *const c_void,
    out: *mut VkBuffer,
) -> VkResult {
    let began = raw_ns();
    let result = unsafe { BUFFER.get().unwrap()(device, info, alloc, out) };
    let mut op = call(MemoryOp::CreateBuffer, began, result);
    let info = unsafe { &*info };
    op.bytes = info.size;
    op.usage = info.usage;
    if result == VK_SUCCESS {
        op.resource = unsafe { *out };
    }
    let _cost = pengvin_probe::tally!("profiler: memory records");
    op.emit();
    result
}

unsafe extern "system" fn image(
    device: VkDevice,
    info: *const VkImageCreateInfo,
    alloc: *const c_void,
    out: *mut VkImage,
) -> VkResult {
    let began = raw_ns();
    let result = unsafe { IMAGE.get().unwrap()(device, info, alloc, out) };
    let mut op = call(MemoryOp::CreateImage, began, result);
    let info = unsafe { &*info };
    op.format = info.format;
    op.usage = info.usage;
    (op.width, op.height, op.depth) = (info.extent.width, info.extent.height, info.extent.depth);
    if result == VK_SUCCESS {
        op.resource = unsafe { *out };
    }
    let _cost = pengvin_probe::tally!("profiler: memory records");
    op.emit();
    result
}

unsafe extern "system" fn free(device: VkDevice, memory: VkDeviceMemory, alloc: *const c_void) {
    let began = raw_ns();
    unsafe { FREE.get().unwrap()(device, memory, alloc) };
    let _cost = pengvin_probe::tally!("profiler: memory records");
    MemoryOperation {
        memory,
        ..call(MemoryOp::Free, began, VK_SUCCESS)
    }
    .emit();
}

macro_rules! resource {
    ($ty:ty, $destroy:ident, $drop:ident, $d:ident, $bind:ident, $set:ident, $b:ident) => {
        unsafe extern "system" fn $destroy(device: VkDevice, resource: $ty, alloc: *const c_void) {
            let began = raw_ns();
            unsafe { $drop.get().unwrap()(device, resource, alloc) };
            let _cost = pengvin_probe::tally!("profiler: memory records");
            MemoryOperation {
                resource,
                ..call(MemoryOp::$d, began, VK_SUCCESS)
            }
            .emit();
        }

        unsafe extern "system" fn $bind(
            device: VkDevice,
            resource: $ty,
            memory: VkDeviceMemory,
            offset: VkDeviceSize,
        ) -> VkResult {
            let began = raw_ns();
            let result = unsafe { $set.get().unwrap()(device, resource, memory, offset) };
            let _cost = pengvin_probe::tally!("profiler: memory records");
            MemoryOperation {
                resource,
                memory,
                offset,
                ..call(MemoryOp::$b, began, result)
            }
            .emit();
            result
        }
    };
}
resource!(
    VkBuffer,
    drop_buffer,
    DROP_BUFFER,
    DestroyBuffer,
    bind_buffer,
    BIND_BUFFER,
    BindBuffer
);
resource!(
    VkImage,
    drop_image,
    DROP_IMAGE,
    DestroyImage,
    bind_image,
    BIND_IMAGE,
    BindImage
);

pub(crate) fn sparse(
    began: u64,
    ended: u64,
    result: VkResult,
    submit: u64,
    pages: &[(VkBuffer, Vec<VkSparseMemoryBind>)],
) {
    let mut op = MemoryOperation {
        ended,
        submit,
        ..call(MemoryOp::Sparse, began, result)
    };
    op.batch = pengvin_probe::id();
    for (buffer, ranges) in pages {
        for range in ranges {
            op.bytes = op.bytes.saturating_add(range.size);
            SparseRange {
                batch: op.batch,
                buffer: *buffer,
                start: range.resourceOffset,
                bytes: range.size,
                memory: range.memory,
                offset: range.memoryOffset,
            }
            .emit();
        }
    }
    let _cost = pengvin_probe::tally!("profiler: memory records");
    op.emit();
}

pub(crate) fn unified(
    began: u64,
    result: VkResult,
    entries: &[VkUnifiedMemoryBindPENGVIN],
    waits: &[VkUnifiedMemoryPointPENGVIN],
    signal: Option<VkUnifiedMemoryPointPENGVIN>,
) {
    let kind = if signal.is_some() {
        MemoryOp::Unified
    } else {
        MemoryOp::Immediate
    };
    let mut op = call(kind, began, result);
    let batch = pengvin_probe::id();
    op.batch = batch;
    for entry in entries {
        op.bytes = op.bytes.saturating_add(entry.size);
        pengvin_probe::emit!(UnifiedRange {
            batch,
            address: entry.address,
            bytes: entry.size,
            pool: entry.pool,
            offset: entry.offset,
            flags: entry.flags
        });
    }
    let _cost = pengvin_probe::tally!("profiler: memory records");
    op.emit();
    if result == VK_SUCCESS
        && let Some(point) = signal
        && point.value != 0
    {
        for wait in waits.iter().filter(|w| w.value != 0) {
            pengvin_probe::emit!(UnifiedPoint {
                batch,
                semaphore: wait.semaphore,
                value: wait.value,
                signal: false
            });
        }
        pengvin_probe::emit!(UnifiedPoint {
            batch,
            semaphore: point.semaphore,
            value: point.value,
            signal: true
        });
    }
}
