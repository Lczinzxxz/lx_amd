use std::ptr::null;

use pengvin_shader::spirv::texel;

use crate::vk::{VkContext, VkError, ffi::*};

pub(super) struct Table {
    ctx: &'static VkContext,
    pub(super) layout: VkDescriptorSetLayout,
    pool: VkDescriptorPool,
    pub(super) set: VkDescriptorSet,
    views: Vec<VkBufferView>,
    destroy: PFN_vkDestroyBufferView,
    /// Windows over the arena (`texel::arena`), not over the card's own addresses.
    pub(super) arena: bool,
    /// The arena's windows are bound as storage texel buffers too (`texel::arena::STORAGE`).
    pub(super) stores: bool,
}

impl Table {
    pub(super) fn new(ctx: &'static VkContext) -> Result<Self, VkError> {
        let mut counts = [0u32; 3];
        for window in texel::windows() {
            counts[window.class as usize] += window.count();
        }
        let reads = counts.iter().sum::<u32>();
        let writes = counts[1] + counts[2];
        let total = reads + writes;
        let limits = &ctx.properties.limits;
        let indexed = &ctx.descriptor_indexing.limits;
        let sampled = super::image_slots(VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, u32::MAX) + reads;
        let storage = super::image_slots(VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, u32::MAX) + writes;
        let all = sampled + storage + 1;
        if !ctx.descriptor_indexing.texel_buffers
            || limits.max_texel_buffer_elements < 1 << texel::LOG_TEXELS
            || limits.max_bound_descriptor_sets <= texel::SET
            || limits.max_per_stage_descriptor_sampled_images < reads
            || limits.max_descriptor_set_sampled_images < reads
            || limits.max_per_stage_descriptor_storage_images < writes
            || limits.max_descriptor_set_storage_images < writes
            || indexed.max_per_stage_descriptor_update_after_bind_storage_images < storage
            || indexed.max_descriptor_set_update_after_bind_storage_images < storage
            || limits.max_per_stage_resources < total
            || indexed.max_per_stage_descriptor_update_after_bind_sampled_images < sampled
            || indexed.max_descriptor_set_update_after_bind_sampled_images < sampled
            || indexed.max_per_stage_update_after_bind_resources < all
            || crate::um::SPACE != (texel::START as usize, texel::END as usize)
        {
            return Err(VkError::Unsupported("texel buffer address windows".into()));
        }
        let proc = ctx.inst.get_device_proc_addr;
        let device = ctx.device;
        let create = unsafe { load_device_fn::<PFN_vkCreateBufferView>(proc, device, c"vkCreateBufferView") }
            .ok_or_else(|| VkError::Unsupported("vkCreateBufferView".into()))?;
        let destroy = unsafe { load_device_fn::<PFN_vkDestroyBufferView>(proc, device, c"vkDestroyBufferView") }
            .ok_or_else(|| VkError::Unsupported("vkDestroyBufferView".into()))?;
        let mut table = Self {
            ctx,
            layout: VK_NULL_HANDLE,
            pool: VK_NULL_HANDLE,
            set: VK_NULL_HANDLE,
            views: Vec::with_capacity(reads as usize),
            destroy,
            arena: false,
            stores: false,
        };
        let bindings: [_; 5] = std::array::from_fn(|i| VkDescriptorSetLayoutBinding {
            binding: i as u32,
            descriptorType: if i < 3 { VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER } else { VK_DESCRIPTOR_TYPE_STORAGE_TEXEL_BUFFER },
            descriptorCount: counts[if i < 3 { i } else { i - 2 }],
            stageFlags: VK_SHADER_STAGE_ALL,
            pImmutableSamplers: null(),
        });
        let layout = VkDescriptorSetLayoutCreateInfo {
            sType: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            pNext: null(),
            flags: 0,
            bindingCount: bindings.len() as u32,
            pBindings: bindings.as_ptr(),
        };
        VkError::check("vkCreateDescriptorSetLayout(texels)", unsafe {
            (ctx.dev.create_descriptor_set_layout)(device, &layout, null(), &mut table.layout)
        })?;
        let sizes = [
            VkDescriptorPoolSize { r#type: VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER, descriptorCount: reads },
            VkDescriptorPoolSize { r#type: VK_DESCRIPTOR_TYPE_STORAGE_TEXEL_BUFFER, descriptorCount: writes },
        ];
        let pool = VkDescriptorPoolCreateInfo {
            sType: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
            pNext: null(),
            flags: 0,
            maxSets: 1,
            poolSizeCount: sizes.len() as u32,
            pPoolSizes: sizes.as_ptr(),
        };
        VkError::check("vkCreateDescriptorPool(texels)", unsafe {
            (ctx.dev.create_descriptor_pool)(device, &pool, null(), &mut table.pool)
        })?;
        table.set = super::allocate_set(ctx, table.pool, table.layout)?;
        for binding in &bindings[..3] {
            let first = table.views.len();
            for window in texel::windows().filter(|w| w.class == binding.binding) {
                let mut properties = VkFormatProperties::default();
                unsafe { (ctx.inst.get_physical_device_format_properties)(ctx.physical_device, window.vk_format, &mut properties) };
                let required = VK_FORMAT_FEATURE_UNIFORM_TEXEL_BUFFER_BIT
                    | if window.class == 0 { 0 } else { VK_FORMAT_FEATURE_STORAGE_TEXEL_BUFFER_BIT };
                if properties.bufferFeatures & required != required {
                    return Err(VkError::Unsupported(format!("texel buffer format {}", window.vk_format)));
                }
                for k in 0..window.count() {
                    let at = texel::START + u64::from(k) * window.bytes();
                    let range = window.bytes().min(texel::END - at);
                    let (buffer, offset) = crate::um::identity_buffer_at(at, range)
                        .ok_or_else(|| VkError::Unsupported(format!("no buffer at {at:#x} for {range} bytes")))?;
                    let info = VkBufferViewCreateInfo {
                        sType: VK_STRUCTURE_TYPE_BUFFER_VIEW_CREATE_INFO,
                        pNext: null(),
                        flags: 0,
                        buffer,
                        format: window.vk_format,
                        offset,
                        range,
                    };
                    let mut view = VK_NULL_HANDLE;
                    VkError::check("vkCreateBufferView(texels)", unsafe { create(device, &info, null(), &mut view) })?;
                    table.views.push(view);
                }
            }
            let mut write = super::descriptor(table.set, binding.binding, 0, binding.descriptorType, null(), null());
            write.descriptorCount = binding.descriptorCount;
            write.pTexelBufferView = table.views[first..].as_ptr();
            unsafe { (ctx.dev.update_descriptor_sets)(device, 1, &write, 0, null()) };
            if binding.binding != 0 {
                write.dstBinding = binding.binding + 2;
                write.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_TEXEL_BUFFER;
                unsafe { (ctx.dev.update_descriptor_sets)(device, 1, &write, 0, null()) };
            }
        }
        Ok(table)
    }

    /// The arena's windows: a row a format, a window at each GiB, all in one array of float class (an AMD card takes the
    /// number class from the view).
    pub(super) fn over_arena(ctx: &'static VkContext) -> Result<Self, VkError> {
        use texel::arena::{LOG_WINDOW, WINDOW_BYTES, WINDOWS, rows};
        let refuse = |what: &str| VkError::Unsupported(what.into());
        let provider = ctx.title_provider().map_err(|_| refuse("no title memory"))?;
        let arena = provider.arena().ok_or_else(|| refuse("no arena"))?;
        let buffer = arena.whole_buffer().ok_or_else(|| refuse("the arena is more than one buffer"))?;
        let count = rows().count() as u32 * WINDOWS;
        let limits = &ctx.properties.limits;
        let indexed = &ctx.descriptor_indexing.limits;
        let sampled = super::image_slots(VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, u32::MAX) + count;
        let all = sampled + super::image_slots(VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, u32::MAX) + 1;
        if !ctx.descriptor_indexing.texel_buffers
            || limits.max_bound_descriptor_sets <= texel::SET
            || limits.max_per_stage_descriptor_sampled_images < count
            || limits.max_descriptor_set_sampled_images < count
            || limits.max_per_stage_resources < count
            || indexed.max_per_stage_descriptor_update_after_bind_sampled_images < sampled
            || indexed.max_descriptor_set_update_after_bind_sampled_images < sampled
            || indexed.max_per_stage_update_after_bind_resources < all
        {
            return Err(refuse("texel buffer views of the arena: the driver's limits"));
        }
        // RADV names 2^29 elements but gives a view as many as its range has (`radv_buffer_view_init`); the short views its
        // number asks for would end before the buffers of a window's second half.
        let elements = if ctx.driver_id == VK_DRIVER_ID_MESA_RADV { u32::MAX } else { limits.max_texel_buffer_elements };
        if u64::from(elements) < WINDOW_BYTES - 1 {
            return Err(refuse("texel buffer views of the arena: maxTexelBufferElements"));
        }
        for (format, _) in rows() {
            let mut properties = VkFormatProperties::default();
            unsafe { (ctx.inst.get_physical_device_format_properties)(ctx.physical_device, format, &mut properties) };
            if properties.bufferFeatures & VK_FORMAT_FEATURE_UNIFORM_TEXEL_BUFFER_BIT == 0 {
                return Err(VkError::Unsupported(format!("texel buffer format {format}")));
            }
        }
        // Stores, and loads of what a program writes, need the same views as storage texel buffers. A driver without them
        // for one of the formats keeps those in software.
        let writes = count + 1;
        let storage = super::image_slots(VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, u32::MAX) + writes;
        let short = rows().find(|&(format, _)| {
            let mut properties = VkFormatProperties::default();
            unsafe { (ctx.inst.get_physical_device_format_properties)(ctx.physical_device, format, &mut properties) };
            properties.bufferFeatures & VK_FORMAT_FEATURE_STORAGE_TEXEL_BUFFER_BIT == 0
        });
        let stores = std::env::var_os("PENGVIN_NO_ARENA_STORES").is_none()
            && short.is_none()
            && limits.max_per_stage_descriptor_storage_images >= writes
            && limits.max_descriptor_set_storage_images >= writes
            && limits.max_per_stage_resources >= count + writes
            && indexed.max_per_stage_descriptor_update_after_bind_storage_images >= storage
            && indexed.max_descriptor_set_update_after_bind_storage_images >= storage
            && indexed.max_per_stage_update_after_bind_resources >= all + writes;
        if !stores {
            tracing::info!(format = short.map(|row| row.0), "formatted stores are made in software");
        }
        let proc = ctx.inst.get_device_proc_addr;
        let device = ctx.device;
        let create = unsafe { load_device_fn::<PFN_vkCreateBufferView>(proc, device, c"vkCreateBufferView") }
            .ok_or_else(|| refuse("vkCreateBufferView"))?;
        let destroy = unsafe { load_device_fn::<PFN_vkDestroyBufferView>(proc, device, c"vkDestroyBufferView") }
            .ok_or_else(|| refuse("vkDestroyBufferView"))?;
        let mut table = Self {
            ctx,
            layout: VK_NULL_HANDLE,
            pool: VK_NULL_HANDLE,
            set: VK_NULL_HANDLE,
            views: Vec::with_capacity(writes as usize),
            destroy,
            arena: true,
            stores,
        };
        let kinds = [VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER, VK_DESCRIPTOR_TYPE_STORAGE_TEXEL_BUFFER];
        let used = 1 + usize::from(stores);
        let counts = [count, writes];
        let bindings: [_; 2] = std::array::from_fn(|i| VkDescriptorSetLayoutBinding {
            binding: i as u32,
            descriptorType: kinds[i],
            descriptorCount: counts[i],
            stageFlags: VK_SHADER_STAGE_ALL,
            pImmutableSamplers: null(),
        });
        let layout = VkDescriptorSetLayoutCreateInfo {
            sType: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            pNext: null(),
            flags: 0,
            bindingCount: used as u32,
            pBindings: bindings.as_ptr(),
        };
        VkError::check("vkCreateDescriptorSetLayout(arena texels)", unsafe {
            (ctx.dev.create_descriptor_set_layout)(device, &layout, null(), &mut table.layout)
        })?;
        let sizes: [_; 2] = std::array::from_fn(|i| VkDescriptorPoolSize { r#type: kinds[i], descriptorCount: counts[i] });
        let pool = VkDescriptorPoolCreateInfo {
            sType: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
            pNext: null(),
            flags: 0,
            maxSets: 1,
            poolSizeCount: used as u32,
            pPoolSizes: sizes.as_ptr(),
        };
        VkError::check("vkCreateDescriptorPool(arena texels)", unsafe {
            (ctx.dev.create_descriptor_pool)(device, &pool, null(), &mut table.pool)
        })?;
        table.set = super::allocate_set(ctx, table.pool, table.layout)?;
        for (format, texel) in rows() {
            let most = u64::from(elements) * texel;
            for k in 0..WINDOWS {
                let at = u64::from(k) << LOG_WINDOW;
                // The buffer starts at `origin`, 0 where it is whole; a first window cut short would shift its elements.
                let offset = at.checked_sub(arena.origin()).ok_or_else(|| refuse("the arena does not start at 0"))?;
                let end = (at + WINDOW_BYTES).min(arena.origin() + arena.span());
                if end <= at {
                    return Err(refuse("the arena is short of its 128 GiB"));
                }
                let info = VkBufferViewCreateInfo {
                    sType: VK_STRUCTURE_TYPE_BUFFER_VIEW_CREATE_INFO,
                    pNext: null(),
                    flags: 0,
                    buffer,
                    format,
                    offset,
                    range: (end - at).min(most) / texel * texel,
                };
                let mut view = VK_NULL_HANDLE;
                VkError::check("vkCreateBufferView(arena texels)", unsafe { create(device, &info, null(), &mut view) })?;
                table.views.push(view);
            }
        }
        if stores {
            table.views.push(crate::d3d12x::lean::told_view(ctx, create)?);
        }
        for (binding, &kind) in kinds.iter().enumerate().take(used) {
            let mut write = super::descriptor(table.set, binding as u32, 0, kind, null(), null());
            write.descriptorCount = counts[binding];
            write.pTexelBufferView = table.views.as_ptr();
            unsafe { (ctx.dev.update_descriptor_sets)(device, 1, &write, 0, null()) };
        }
        tracing::info!(views = count, stores, "formatted loads: texel views over the arena");
        Ok(table)
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        let ctx = self.ctx;
        unsafe {
            (ctx.dev.destroy_descriptor_pool)(ctx.device, self.pool, null());
            (ctx.dev.destroy_descriptor_set_layout)(ctx.device, self.layout, null());
            for view in self.views.drain(..) {
                (self.destroy)(ctx.device, view, null());
            }
        }
    }
}
