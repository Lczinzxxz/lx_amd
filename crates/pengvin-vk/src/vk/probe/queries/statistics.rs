use super::*;
use facts::Counted;

// VK_QUERY_TYPE_PIPELINE_STATISTICS returns values in bit order, unlike the
// recording schema. On NVK a graphics bit disables compute accounting (#337).
const GRAPHICS: &[Counted] = &[
    Counted::InputVertices, Counted::InputPrimitives, Counted::VertexInvocations,
    Counted::GeometryInvocations, Counted::GeometryPrimitives,
    Counted::ClipperInvocations, Counted::ClippedPrimitives, Counted::PixelInvocations,
    Counted::HullInvocations, Counted::DomainInvocations,
];
const COMPUTE: &[Counted] = &[Counted::ComputeInvocations];

type Fifo = unsafe extern "system" fn(VkDevice) -> u32;
type Begin = unsafe extern "system" fn(VkCommandBuffer, VkQueryPool, u32, u32);
type End = unsafe extern "system" fn(VkCommandBuffer, VkQueryPool, u32);

pub(super) struct Statistics {
    graphics: Pool,
    compute: Option<Pool>,
    mesh: Option<Pool>,
    passing: Option<Pool>,
    fifo: Option<Fifo>,
    begin: Begin,
    end: End,
}

struct Pool {
    handle: VkQueryPool,
    fields: &'static [Counted],
    free: Arc<Mutex<Vec<u32>>>,
}

pub(super) fn report(ctx: &VkContext, pools: Option<&Statistics>) {
    // Enumerating the physical device does not acquire the profiling lock or alter clocks.
    let enumerate = ctx.performance_query.then(|| unsafe {
        ctx.lib.load_instance_fn::<ash::vk::PFN_vkEnumeratePhysicalDeviceQueueFamilyPerformanceQueryCountersKHR>(
            ctx.instance, c"vkEnumeratePhysicalDeviceQueueFamilyPerformanceQueryCountersKHR",
        )
    }).flatten();
    let indirect = pools.is_some_and(|p| p.indirect(ctx.device));
    if ctx.driver_id == ffi::VK_DRIVER_ID_MESA_NVK && pools.is_some() {
        tracing::info!(indirect, "profiling: NVK indirect dispatch counters at startup");
    }
    for family in 0..ctx.queue_families.len() as u32 {
        let mut counters = 0;
        let enumerated = enumerate.is_some_and(|query| unsafe {
            use ash::vk::{Handle, PhysicalDevice, Result};
            query(PhysicalDevice::from_raw(ctx.physical_device as u64), family, &mut counters,
                std::ptr::null_mut(), std::ptr::null_mut()) == Result::SUCCESS
        });
        pengvin_probe::emit!(QuerySupport {
            vendor: ctx.properties.vendor_id, device: ctx.properties.device_id, driver: ctx.driver_id, family: family,
            pipeline: ctx.pipeline_statistics_query, precise: ctx.precise_occlusion,
            statistics_pool: pools.is_some(), passing_pool: pools.is_some_and(|p| p.passing.is_some()),
            indirect: indirect, performance: ctx.performance_query,
            enumerated: enumerated, counters: counters
        });
    }
}

impl Statistics {
    pub(super) fn start(ctx: &VkContext, create: PFN_vkCreateQueryPool, destroy: PFN_vkDestroyQueryPool) -> Option<Self> {
        let deep = crate::settings::settings().deep;
        if !ctx.pipeline_statistics_query || (deep.every == 0 && deep.slow_ms == 0) {
            return None;
        }
        let begin = found(ctx.device, c"vkCmdBeginQuery")?;
        let end = found(ctx.device, c"vkCmdEndQuery")?;
        let nvk = ctx.driver_id == ffi::VK_DRIVER_ID_MESA_NVK;
        // Older NVK reads a counted indirect dispatch with an indirect push,
        // which lost the AD103 channel in the #337 tour. Require the FIFO path.
        let fifo = if nvk { found::<Fifo>(ctx.device, c"vkGetNvkFifoInvocationsPENGVIN") } else { None };
        let device = ctx.device;
        let make = |pipeline_statistics, fields, blocks| {
            let info = VkQueryPoolCreateInfo {
                sType: VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO,
                pNext: std::ptr::null(),
                flags: 0,
                queryType: if pipeline_statistics == 0 { ffi::VK_QUERY_TYPE_OCCLUSION } else { ffi::VK_QUERY_TYPE_PIPELINE_STATISTICS },
                queryCount: blocks * QUERIES,
                pipelineStatistics: pipeline_statistics,
            };
            let mut handle = 0;
            let made = unsafe { create(device, &info, std::ptr::null(), &mut handle) };
            if made != ffi::VK_SUCCESS {
                tracing::warn!(made, "profiling: pipeline statistics unavailable, keeping timestamps");
                return None;
            }
            Some(Pool { handle, fields, free: Arc::new(Mutex::new((0..blocks).rev().collect())) })
        };
        let pixels = |blocks| make(0x80, &[Counted::PixelInvocations], blocks);
        if !nvk {
            return Some(Self { graphics: pixels(CHUNKS)?, compute: None, mesh: None, passing: None, begin, end, fifo });
        }
        const BLOCKS: u32 = 4096;
        let graphics = make(0x3ff, GRAPHICS, BLOCKS)?;
        let Some(compute) = make(0x400, COMPUTE, BLOCKS) else {
            unsafe { destroy(device, graphics.handle, std::ptr::null()) };
            return None;
        };
        let passing = if ctx.precise_occlusion { make(0, &[], BLOCKS) } else { None };
        // Mesh draws cannot run inside a query with input assembly bits (Vulkan vkCmdDrawMeshTasksEXT).
        let mesh = pixels(BLOCKS);
        Some(Self { graphics, compute: Some(compute), mesh, passing, begin, end, fifo })
    }

    pub(super) fn destroy(&self, queries: &Queries) {
        for pool in std::iter::once(&self.graphics).chain(&self.compute).chain(&self.mesh).chain(&self.passing) {
            unsafe { (queries.destroy_pool)(queries.device, pool.handle, std::ptr::null()) };
        }
    }

    fn indirect(&self, device: VkDevice) -> bool {
        // nvk_fifo_invocations can become true after SM120 sets um_graphics_window (#392).
        self.fifo.is_some_and(|supported| unsafe { supported(device) != 0 })
    }

    fn pool(&self, device: VkDevice, kind: Command) -> Option<&Pool> {
        match kind {
            Command::Draw | Command::DrawIndexed | Command::DrawIndirect | Command::DrawIndexedIndirect => Some(&self.graphics),
            Command::Mesh | Command::MeshIndirect if self.compute.is_none() => Some(&self.graphics),
            Command::Mesh | Command::MeshIndirect => self.mesh.as_ref(),
            Command::DispatchIndirect if self.indirect(device) => self.compute.as_ref(),
            // generated::ComputePass::record groups compute only. Count the whole batch
            // without assigning its work to the last bound shader (#337).
            Command::Dispatch | Command::Generated => self.compute.as_ref(),
            _ => None,
        }
    }
}

pub(super) struct Samples {
    pub(super) pool: VkQueryPool,
    pub(super) fields: &'static [Counted],
    free: Arc<Mutex<Vec<u32>>>,
    pub(super) chunks: Vec<u32>,
    pub(super) indices: Vec<u32>,
}

impl Drop for Samples {
    fn drop(&mut self) {
        self.free.lock().unwrap_or_else(|e| e.into_inner()).append(&mut self.chunks);
    }
}

impl Samples {
    // A precise occlusion query returns one value without a pipeline mask.
    pub(super) fn width(&self) -> usize {
        self.fields.len().max(1)
    }

    pub(super) fn words(&self) -> usize {
        self.indices.len() * (self.width() + 1)
    }

    pub(super) fn batches(&self, list: u64, indices: &[u32], values: &[u64], mut send: impl FnMut(&[u64])) {
        let width = self.width();
        let mut args = [0; pengvin_probe::layout::ARGS_MOST];
        args[0] = list;
        args[1] = width as u64;
        args[2] = pengvin_probe::layout::PASSING;
        for (slot, &field) in args[2..].iter_mut().zip(self.fields) {
            *slot = field as u64;
        }
        let header = 2 + width;
        let mut used = header;
        for (&index, row) in indices.iter().zip(values.chunks_exact(width + 1)) {
            if row[width] == 0 {
                pengvin_probe::count!("card: unavailable pipeline statistics", 1);
                continue;
            }
            if used + width + 1 > args.len() {
                send(&args[..used]);
                used = header;
            }
            args[used] = u64::from(index);
            args[used + 1..used + 1 + width].copy_from_slice(&row[..width]);
            used += width + 1;
        }
        if used > header {
            send(&args[..used]);
        }
    }

    pub(super) fn emit(&self, list: u64, indices: &[u32], values: &[u64]) {
        self.batches(list, indices, values, |args| {
            pengvin_probe::driver_fact(u32::from(pengvin_probe::layout::CARD_BATCH), args);
        });
    }

    pub(super) fn host(&self, queries: &Queries, list: u64) {
        let stride = (self.width() + 1) * 8;
        let mut values = [0u64; QUERIES as usize * (GRAPHICS.len() + 1)];
        for (&chunk, indices) in self.chunks.iter().zip(self.indices.chunks(QUERIES as usize)) {
            let got = unsafe {
                (queries.results)(queries.device, self.pool, chunk * QUERIES, indices.len() as u32,
                    stride * indices.len(), values.as_mut_ptr().cast(), stride as u64, VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WITH_AVAILABILITY_BIT)
            };
            if got == ffi::VK_SUCCESS {
                self.emit(list, indices, &values);
            } else {
                pengvin_probe::count!("card: unreadable pipeline statistics chunks", 1);
            }
        }
    }
}

impl Queries {
    fn sample(&self, cmd: VkCommandBuffer, pool: &Pool) -> Option<(VkQueryPool, u32)> {
        if self.destroyed.load(Ordering::Acquire) {
            return None;
        }
        let mut lists = self.lists(cmd as u64);
        let q = lists.get_mut(&(cmd as u64))?;
        if !q.deep || q.closed || q.active_queries != 0 || q.unstamped != 0 || q.used == 0 {
            return None;
        }
        // Reserve the closing stamp first so a counter can never outlive its command (#337).
        if q.used % QUERIES == 0 && q.chunks.len() == (q.used / QUERIES) as usize {
            self.take_chunk(q)?;
        }
        let samples = match q.samples.iter_mut().find(|s| s.pool == pool.handle) {
            Some(samples) => samples,
            None => {
                q.samples.push(Samples {
                    pool: pool.handle, fields: pool.fields, free: pool.free.clone(),
                    chunks: Vec::new(), indices: Vec::new(),
                });
                q.samples.last_mut()?
            }
        };
        let slot = samples.indices.len() as u32 % QUERIES;
        if slot == 0 {
            let chunk = self.reserve(&q.usage, &mut q.resets, pool.handle, &pool.free)?;
            samples.chunks.push(chunk);
        }
        samples.indices.push(q.used - 1);
        Some((pool.handle, samples.chunks.last()? * QUERIES + slot))
    }

    pub(super) fn measure(&self, cmd: VkCommandBuffer, kind: Command, issue: impl FnOnce(), detail: impl FnOnce(&mut super::Commands) -> u64) {
        let hint = &self.hints[shard(cmd as u64)];
        if hint.bare.load(Ordering::Relaxed) == cmd {
            return issue();
        }
        if hint.shallow.load(Ordering::Relaxed) != cmd
            && let Some(stats) = &self.statistics
            && let Some(target) = stats.pool(self.device, kind)
        {
            let setup = pengvin_probe::tally!("profiler: statistics setup");
            let Some((pool, slot)) = self.sample(cmd, target) else {
                drop(setup);
                issue();
                return self.stamp_detail(cmd, Some(kind), detail);
            };
            // vkCmdBeginQuery permits different types together. The title-query
            // guard in sample applies to both, including the title's own occlusion.
            let passing = stats.passing.as_ref().filter(|_| target.handle == stats.graphics.handle)
                .and_then(|coverage| self.sample(cmd, coverage));
            unsafe { (stats.begin)(cmd, pool, slot, 0) };
            if let Some((p, i)) = passing {
                unsafe { (stats.begin)(cmd, p, i, ffi::VK_QUERY_CONTROL_PRECISE_BIT) };
            }
            drop(setup);
            issue();
            let _finish = pengvin_probe::tally!("profiler: statistics finish");
            if let Some((p, i)) = passing {
                unsafe { (stats.end)(cmd, p, i) };
            }
            unsafe { (stats.end)(cmd, pool, slot) };
        } else {
            issue();
        }
        self.stamp_detail(cmd, Some(kind), detail);
    }

    pub(super) fn title_query(&self, cmd: VkCommandBuffer, begin: bool) {
        if self.statistics.is_some() && let Some(q) = self.lists(cmd as u64).get_mut(&(cmd as u64)) {
            if begin {
                q.active_queries += 1;
            } else {
                q.active_queries = q.active_queries.saturating_sub(1);
            }
        }
    }
}

// Bypass these hooks for the profiler's own queries. A title query can span
// multiple draws and Vulkan forbids nesting queries of the same type (#337).
pub(super) static BEGIN: AtomicUsize = AtomicUsize::new(0);
pub(super) static END: AtomicUsize = AtomicUsize::new(0);

pub(super) unsafe extern "system" fn begin(cmd: VkCommandBuffer, pool: VkQueryPool, index: u32, flags: u32) {
    let real: Begin = unsafe { std::mem::transmute(BEGIN.load(Ordering::Acquire)) };
    if let Some((_, queries)) = queries() {
        queries.title_query(cmd, true);
    }
    unsafe { real(cmd, pool, index, flags) };
}

pub(super) unsafe extern "system" fn end(cmd: VkCommandBuffer, pool: VkQueryPool, index: u32) {
    let real: End = unsafe { std::mem::transmute(END.load(Ordering::Acquire)) };
    unsafe { real(cmd, pool, index) };
    if let Some((_, queries)) = queries() {
        queries.title_query(cmd, false);
    }
}
