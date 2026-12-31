use super::{AtomicUsize, FastMap, LazyLock, Mutex, Ordering, c_void, facts, ffi};

pub(super) static CREATE: AtomicUsize = AtomicUsize::new(0);
pub(super) static DESTROY: AtomicUsize = AtomicUsize::new(0);

// vkCmdCopyImage2 carries opaque handles, and its images can predate Queries::start.
static FORMATS: LazyLock<Mutex<FastMap<ffi::VkImage, ffi::VkFormat>>> = LazyLock::new(Mutex::default);

pub(super) fn track_images() -> bool {
    let deep = crate::settings::settings().deep;
    deep.every != 0 || deep.slow_ms != 0
}

pub(super) unsafe extern "system" fn create(
    device: ffi::VkDevice, info: *const ffi::VkImageCreateInfo, allocator: *const c_void, out: *mut ffi::VkImage,
) -> ffi::VkResult {
    let real: ffi::PFN_vkCreateImage = unsafe { std::mem::transmute(CREATE.load(Ordering::Acquire)) };
    let result = unsafe { real(device, info, allocator, out) };
    if result == ffi::VK_SUCCESS {
        let (info, handle) = unsafe { (&*info, *out) };
        if info.samples == ffi::VK_SAMPLE_COUNT_1_BIT && u64::from(info.format) <= facts::DETAIL_FORMAT_MASK {
            FORMATS.lock().unwrap_or_else(|e| e.into_inner()).insert(handle, info.format);
        }
    }
    result
}

pub(super) unsafe extern "system" fn destroy(device: ffi::VkDevice, handle: ffi::VkImage, allocator: *const c_void) {
    FORMATS.lock().unwrap_or_else(|e| e.into_inner()).remove(&handle);
    let real: ffi::PFN_vkDestroyImage = unsafe { std::mem::transmute(DESTROY.load(Ordering::Acquire)) };
    unsafe { real(device, handle, allocator) };
}

pub(super) fn draw(count: u32, instances: u32) -> u64 {
    u64::from(count) | u64::from(instances) << 32
}

pub(super) fn groups(x: u32, y: u32, z: u32) -> u64 {
    (u64::from(x) * u64::from(y)).checked_mul(u64::from(z)).unwrap_or(0)
}

pub(super) fn bytes(size: u64) -> u64 {
    if size == ffi::VK_WHOLE_SIZE { 0 } else { size }
}

pub(super) unsafe fn copies<T>(count: u32, regions: *const T, size: impl Fn(&T) -> u64) -> u64 {
    if count == 0 || regions.is_null() {
        return 0;
    }
    // Vulkan keeps these regions readable until the vkCmdCopy* thunk returns.
    let regions = unsafe { std::slice::from_raw_parts(regions, count as usize) };
    regions.iter().map(size).try_fold(0u64, u64::checked_add).map_or(0, bytes)
}

// Details carries just one 2D extent (facts::DETAIL_*). Preserve the unknown
// value for multi-region and 3D transfers instead of reporting only a slice.
pub(super) unsafe fn one<T>(count: u32, regions: *const T, describe: impl FnOnce(&T) -> u64) -> u64 {
    if count == 1 && !regions.is_null() {
        unsafe { describe(&*regions) }
    } else {
        0
    }
}

pub(super) fn image(extent: ffi::VkExtent3D, layers: u32) -> u64 {
    let (width, height, layers) = (u64::from(extent.width), u64::from(extent.height), u64::from(layers));
    if extent.depth != 1 || width > facts::DETAIL_WIDTH || height > facts::DETAIL_WIDTH || layers > facts::DETAIL_LAYERS_MASK {
        return 0;
    }
    width | height << facts::DETAIL_HEIGHT | layers << facts::DETAIL_LAYERS
}

fn formatted(extent: ffi::VkExtent3D, layers: u32, format: ffi::VkFormat) -> u64 {
    match image(extent, layers) {
        0 => 0,
        area => area | u64::from(format) << facts::DETAIL_FORMAT,
    }
}

fn copy(
    formats: &FastMap<ffi::VkImage, ffi::VkFormat>, src: ffi::VkImage, dst: ffi::VkImage, region: &ffi::VkImageCopy2,
) -> u64 {
    use ffi::{VK_IMAGE_ASPECT_COLOR_BIT as COLOR, VK_IMAGE_ASPECT_DEPTH_BIT as DEPTH, VK_IMAGE_ASPECT_STENCIL_BIT as STENCIL};

    let format = match (region.srcSubresource.aspectMask, region.dstSubresource.aspectMask) {
        (COLOR, COLOR) => match (formats.get(&src), formats.get(&dst)) {
            // vkCmdCopyImage2 uses source texels, which can differ from destination blocks.
            (Some(&a), Some(&b)) if a == b || (a < ffi::VK_FORMAT_D16_UNORM && b < ffi::VK_FORMAT_D16_UNORM) => a,
            _ => 0,
        },
        // sync_twin copies a single plane. The color image describes that plane in both directions.
        (COLOR, DEPTH | STENCIL) => formats.get(&src).copied().unwrap_or(0),
        (DEPTH | STENCIL, COLOR) => formats.get(&dst).copied().unwrap_or(0),
        _ => 0,
    };
    formatted(region.extent, region.dstSubresource.layerCount, format)
}

pub(super) unsafe fn copy_image(info: *const ffi::VkCopyImageInfo2) -> u64 {
    let info = unsafe { &*info };
    unsafe {
        one(info.regionCount, info.pRegions, |region| {
            let formats = FORMATS.lock().unwrap_or_else(|e| e.into_inner());
            copy(&formats, info.srcImage, info.dstImage, region)
        })
    }
}

pub(super) fn transfer(handle: ffi::VkImage, extent: ffi::VkExtent3D, subresource: ffi::VkImageSubresourceLayers) -> u64 {
    let format = if subresource.aspectMask == ffi::VK_IMAGE_ASPECT_COLOR_BIT {
        FORMATS.lock().unwrap_or_else(|e| e.into_inner()).get(&handle).copied().unwrap_or(0)
    } else {
        0
    };
    formatted(extent, subresource.layerCount, format)
}

pub(super) fn buffer_image(handle: ffi::VkImage, region: &ffi::VkBufferImageCopy2) -> u64 {
    transfer(handle, region.imageExtent, region.imageSubresource)
}

pub(super) unsafe fn memory_image(info: *const ffi::VkCopyDeviceMemoryImageInfo) -> u64 {
    let info = unsafe { &*info };
    unsafe { one(info.regionCount, info.regions, |r| transfer(info.image, r.extent, r.subresource)) }
}

pub(super) fn blit(dst: ffi::VkImage, region: &ffi::VkImageBlit2) -> u64 {
    let [a, b] = region.dstOffsets;
    let extent = ffi::VkExtent3D { width: a.x.abs_diff(b.x), height: a.y.abs_diff(b.y), depth: a.z.abs_diff(b.z) };
    transfer(dst, extent, region.dstSubresource)
}

pub(super) fn clear(region: &ffi::VkClearRect) -> u64 {
    let area = region.rect.extent;
    image(ffi::VkExtent3D { width: area.width, height: area.height, depth: 1 }, region.layerCount)
}
