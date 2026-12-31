use std::ffi::{CStr, c_void};
use std::sync::{Arc, LazyLock, Mutex};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use pengvin_probe::facts::{self, Command};

use super::super::context::VkContext;
use super::super::ffi;
use super::super::ffi::{
    PFN_vkDestroyQueryPool, PFN_vkResetCommandBuffer, PFN_vkResetCommandPool,
    PFN_vkAllocateCommandBuffers, PFN_vkCmdWriteTimestamp2, PFN_vkCreateQueryPool, PFN_vkDestroyCommandPool,
    PFN_vkFreeCommandBuffers, PFN_vkGetQueryPoolResults, PFN_vkResetQueryPool, VK_PIPELINE_BIND_POINT_COMPUTE,
    VK_PIPELINE_BIND_POINT_GRAPHICS, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, VK_QUERY_RESULT_64_BIT,
    VK_QUERY_RESULT_WITH_AVAILABILITY_BIT, VK_QUERY_TYPE_TIMESTAMP, VK_SHADER_STAGE_COMPUTE_BIT, VK_SHADER_STAGE_FRAGMENT_BIT,
    VK_SHADER_STAGE_GEOMETRY_BIT, VK_SHADER_STAGE_MESH_BIT_EXT, VK_SHADER_STAGE_TASK_BIT_EXT, VK_SHADER_STAGE_TESSELLATION_CONTROL_BIT,
    VK_SHADER_STAGE_TESSELLATION_EVALUATION_BIT, VK_SHADER_STAGE_VERTEX_BIT, VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO,
    VkCommandBuffer, VkCommandBufferAllocateInfo, VkCommandPool, VkDevice, VkQueryPool, VkQueryPoolCreateInfo,
    VkQueueFamilyProperties,
};
use super::{PROBE, Probe, SHARDS, Stamper, shard};
use crate::fast_hash::FastMap;

mod barrier;
mod detail;
mod statistics;
use statistics::{Samples, Statistics};

// Short lists each pin a chunk until their command pool resets.
const QUERIES: u32 = 32;
const CHUNKS: u32 = 1_048_576 / QUERIES;
// as PengVIn's RADV keys a draw's shader objects
const GRAPHICS_STAGES: [u32; 7] = [
    VK_SHADER_STAGE_VERTEX_BIT,
    VK_SHADER_STAGE_TESSELLATION_CONTROL_BIT,
    VK_SHADER_STAGE_TESSELLATION_EVALUATION_BIT,
    VK_SHADER_STAGE_GEOMETRY_BIT,
    VK_SHADER_STAGE_TASK_BIT_EXT,
    VK_SHADER_STAGE_MESH_BIT_EXT,
    VK_SHADER_STAGE_FRAGMENT_BIT,
];

pub(super) struct Queries {
    device: VkDevice,
    pool: VkQueryPool,
    statistics: Option<Statistics>,
    destroyed: AtomicBool,
    destroy_pool: PFN_vkDestroyQueryPool,
    free: Arc<Mutex<Vec<u32>>>,
    resets: Mutex<FastMap<u32, ResetPool>>,
    write: PFN_vkCmdWriteTimestamp2,
    reset: PFN_vkResetQueryPool,
    results: PFN_vkGetQueryPoolResults,
    lists: [Mutex<FastMap<u64, Queried>>; SHARDS],
    hints: [Hint; SHARDS],
}

// Vulkan externally synchronizes recording of each command buffer. began and
// forget replace its hint even on handle reuse. A collision with another list
// only sends measure back through the locked lookup (#337).
#[derive(Default)]
struct Hint {
    bare: AtomicUsize,
    shallow: AtomicUsize,
}

// the command buffers of each pool, kept from before the probe starts, so a destroyed pool lets go of its lists
static POOLS: LazyLock<Mutex<FastMap<VkCommandPool, Vec<u64>>>> = LazyLock::new(Mutex::default);

#[derive(Default)]
pub(super) enum Usage {
    #[default]
    Unordered,
    Single,
    Title { owner: u64, frame: u64, family: u32 },
}

#[derive(Debug, PartialEq)]
pub(super) enum Read {
    Host,
    Copy(u64, u32),
}

#[derive(Default)]
struct Queried {
    list: u64,
    deep: bool,
    active_queries: u32,
    samples: Vec<Samples>,
    chunks: Vec<u32>,
    used: u32,
    unstamped: u32,
    call: u32,
    bound: Bound,
    commands: Commands,
    resets: Vec<VkCommandBuffer>,
    title: Option<Arc<Title>>,
    closed: bool,
    usage: Usage,
    submitted: bool,
    read: bool,
}

#[derive(Default)]
struct Commands {
    packed: Vec<u64>,
    origins: Vec<u64>,
    details: Vec<u64>,
    builds: Vec<facts::RayBuild>,
    barriers: Vec<facts::BarrierScope>,
}

struct Title {
    samples: Vec<Samples>,
    chunks: Vec<u32>,
    free: Arc<Mutex<Vec<u32>>>,
    commands: Commands,
    resets: Vec<VkCommandBuffer>,
}

impl Drop for Title {
    fn drop(&mut self) {
        self.free.lock().unwrap_or_else(|e| e.into_inner()).append(&mut self.chunks);
    }
}

// A reset must still be possible if allocating or recording a readback fails at submit.
// Cache one simultaneous-use reset per chunk and queue family before writing any stamps.
#[derive(Default)]
struct ResetPool {
    pool: VkCommandPool,
    commands: FastMap<(VkQueryPool, u32), VkCommandBuffer>,
    spare: VkCommandBuffer,
}

impl ResetPool {
    fn reserve(&mut self, family: u32, queries: VkQueryPool, chunk: u32) -> Option<VkCommandBuffer> {
        if let Some(&cmd) = self.commands.get(&(queries, chunk)) {
            return Some(cmd);
        }
        let ctx = VkContext::global().ok()?;
        if self.pool == 0 {
            let info = ffi::VkCommandPoolCreateInfo {
                sType: ffi::VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                pNext: std::ptr::null(),
                flags: ffi::VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
                queueFamilyIndex: family,
            };
            let mut pool = 0;
            if unsafe { (ctx.dev.create_command_pool)(ctx.device, &info, std::ptr::null(), &mut pool) } != ffi::VK_SUCCESS {
                return None;
            }
            self.pool = pool;
        }
        if self.spare == 0 {
            let info = VkCommandBufferAllocateInfo {
                sType: ffi::VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                pNext: std::ptr::null(),
                commandPool: self.pool,
                level: ffi::VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                commandBufferCount: 1,
            };
            if unsafe { (ctx.dev.allocate_command_buffers)(ctx.device, &info, &mut self.spare) } != ffi::VK_SUCCESS {
                return None;
            }
        }
        let cmd = self.spare;
        let begin = ffi::VkCommandBufferBeginInfo {
            sType: ffi::VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            pNext: std::ptr::null(),
            flags: ffi::VK_COMMAND_BUFFER_USAGE_SIMULTANEOUS_USE_BIT,
            pInheritanceInfo: std::ptr::null(),
        };
        if unsafe { (ctx.dev.begin_command_buffer)(cmd, &begin) } != ffi::VK_SUCCESS {
            return None;
        }
        unsafe { (ctx.dev.cmd_reset_query_pool)(cmd, queries, chunk * QUERIES, QUERIES) };
        if unsafe { (ctx.dev.end_command_buffer)(cmd) } != ffi::VK_SUCCESS {
            return None;
        }
        self.spare = 0;
        self.commands.insert((queries, chunk), cmd);
        Some(cmd)
    }
}

#[derive(Default)]
struct Bound {
    graphics: [u64; 8],
    compute: [u64; 2],
    state: Option<(bool, u64)>,
}

impl Bound {
    // keyed as PengVIn's RADV keys a command's state: the pipeline, then each stage's shader object
    fn state(&mut self, kind: Command) -> u64 {
        let graphics = match kind {
            Command::Draw | Command::DrawIndexed | Command::DrawIndirect | Command::DrawIndexedIndirect | Command::Mesh | Command::MeshIndirect => true,
            Command::Dispatch | Command::DispatchIndirect => false,
            _ => return 0,
        };
        if let Some((was, id)) = self.state
            && was == graphics
        {
            return id;
        }
        let key: &[u64] = if graphics { &self.graphics } else { &self.compute };
        let id = super::state(std::ptr::null_mut(), key[0], key[1..].as_ptr(), key.len() as u32 - 1);
        self.state = Some((graphics, id));
        id
    }
}

pub(super) fn found<T: Copy>(device: VkDevice, name: &CStr) -> Option<T> {
    let address = super::super::ffi::driver_proc_addr(device, name)?;
    Some(unsafe { std::mem::transmute_copy::<unsafe extern "system" fn(), T>(&address) })
}

fn queries_supported(
    host_query_reset: bool,
    timestamp_period_ns: f32,
    stamp_families: &[u32],
    families: &[VkQueueFamilyProperties],
) -> Result<(), &'static str> {
    if !host_query_reset {
        return Err("profiling: this driver has no stamps of its own and cannot reset queries from the host, so what the card ran is not recorded; the RADV of deps/mesa stamps");
    }
    // the reader puts the card's ticks on our clock as they are, so a stamp that wraps would be lost
    let narrow = |family: &u32| families.get(*family as usize).is_none_or(|family| family.timestampValidBits < 64);
    if !timestamp_period_ns.is_finite() || timestamp_period_ns <= 0.0 || stamp_families.iter().any(narrow) {
        return Err("profiling: this driver has no stamps of its own and no 64-bit timestamps on every queue we use, so what the card ran is not recorded; the RADV of deps/mesa stamps");
    }
    Ok(())
}

pub(super) fn start(ctx: &VkContext) -> Option<Queries> {
    let families = &ctx.queue_families;
    let (Some(destroy_pool), Some(create), Some(reset), Some(write), Some(results)) = (
        found::<PFN_vkDestroyQueryPool>(ctx.device, c"vkDestroyQueryPool"),
        found::<PFN_vkCreateQueryPool>(ctx.device, c"vkCreateQueryPool"),
        found::<PFN_vkResetQueryPool>(ctx.device, c"vkResetQueryPool"),
        found::<PFN_vkCmdWriteTimestamp2>(ctx.device, c"vkCmdWriteTimestamp2"),
        found::<PFN_vkGetQueryPoolResults>(ctx.device, c"vkGetQueryPoolResults"),
    ) else {
        tracing::warn!("profiling: this driver has neither PengVIn's stamps nor timestamp queries, so what the card ran is not recorded");
        return None;
    };
    if let Err(why) = queries_supported(ctx.host_query_reset, ctx.properties.limits.timestamp_period, &ctx.stamp_families(), families) {
        tracing::warn!("{why}");
        return None;
    }
    let info = VkQueryPoolCreateInfo {
        sType: VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO,
        pNext: std::ptr::null(),
        flags: 0,
        queryType: VK_QUERY_TYPE_TIMESTAMP,
        queryCount: QUERIES * CHUNKS,
        pipelineStatistics: 0,
    };
    let mut pool = 0;
    let made = unsafe { create(ctx.device, &info, std::ptr::null(), &mut pool) };
    if made != 0 {
        tracing::warn!(made, "profiling: no query pool for the card's stamps");
        return None;
    }
    for (family, properties) in families.iter().enumerate() {
        pengvin_probe::emit!(QueryStamps { family: family as u32, valid_bits: properties.timestampValidBits });
    }
    let statistics = Statistics::start(ctx, create, destroy_pool);
    statistics::report(ctx, statistics.as_ref());
    if statistics.is_some() {
        tracing::info!("profiling: timestamp queries and pipeline statistics on deep frames");
    } else {
        tracing::info!("profiling: timestamp queries measure command intervals without driver counters");
    }
    Some(Queries {
        device: ctx.device,
        pool,
        statistics,
        destroyed: AtomicBool::new(false),
        destroy_pool,
        free: Arc::new(Mutex::new((0..CHUNKS).rev().collect())),
        resets: Mutex::default(),
        write,
        reset,
        results,
        lists: std::array::from_fn(|_| Mutex::new(FastMap::default())),
        hints: std::array::from_fn(|_| Hint::default()),
    })
}

impl Queries {
    fn lists(&self, cmd: u64) -> std::sync::MutexGuard<'_, FastMap<u64, Queried>> {
        self.lists[shard(cmd)].lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn destroy(&self) {
        if !self.destroyed.swap(true, Ordering::AcqRel) {
            let pools = std::mem::take(&mut *self.resets.lock().unwrap_or_else(|e| e.into_inner()));
            for resets in pools.into_values() {
                if resets.pool != 0 && let Ok(ctx) = VkContext::global() {
                    unsafe { (ctx.dev.destroy_command_pool)(self.device, resets.pool, std::ptr::null()) };
                }
            }
            if let Some(stats) = &self.statistics {
                stats.destroy(self);
            }
            unsafe { (self.destroy_pool)(self.device, self.pool, std::ptr::null()) };
        }
    }

    pub(super) fn began(&self, cmd: VkCommandBuffer, list: u64, usage: Usage, deep: bool) {
        let hint = &self.hints[shard(cmd as u64)];
        hint.bare.store(0, Ordering::Relaxed);
        hint.shallow.store(if deep { 0 } else { cmd }, Ordering::Relaxed);
        let stamp = !matches!(usage, Usage::Unordered);
        let old = self.lists(cmd as u64).insert(cmd as u64, Queried { list, usage, deep, ..Queried::default() });
        if let Some(old) = old {
            self.release(old);
        }
        if stamp {
            self.stamp(cmd, None);
        } else {
            pengvin_probe::count!("card: reusable recordings without timestamp queries", 1);
        }
    }

    fn retire(&self, cmd: VkCommandBuffer) -> Option<u64> {
        let old = self.lists(cmd as u64).remove(&(cmd as u64))?;
        let list = old.list;
        self.release(old);
        Some(list)
    }

    pub(super) fn forget(&self, probe: &Probe, cmd: VkCommandBuffer) {
        self.hints[shard(cmd as u64)].bare.store(cmd, Ordering::Relaxed);
        if let Some(list) = self.retire(cmd) {
            let mut cmds = probe.cmds[shard(cmd as u64)].lock().unwrap_or_else(|e| e.into_inner());
            if cmds.get(&(cmd as u64)) == Some(&list) {
                cmds.remove(&(cmd as u64));
            }
            drop(cmds);
            super::forget(probe, list);
        }
    }

    fn release(&self, mut old: Queried) {
        if self.destroyed.load(Ordering::Acquire) {
            return;
        }
        let mut recycle = true;
        if old.closed && !old.submitted {
            pengvin_probe::count!("card: lists closed and never run", 1);
        } else if matches!(old.usage, Usage::Single) && old.submitted && !old.read && old.used > 0 {
            if let Some(ticks) = self.ticks(&old) {
                pengvin_probe::emit!(Stamps { list: old.list, first: 0 }, &ticks);
            } else {
                pengvin_probe::count!("card: timestamp lists unreadable at retirement", 1);
                // keep ranges out of the free list when queries are still pending or unreadable
                recycle = false;
                for samples in &mut old.samples {
                    samples.chunks.clear();
                }
            }
        }
        if recycle && !old.chunks.is_empty() {
            self.free.lock().unwrap_or_else(|e| e.into_inner()).extend(old.chunks);
        }
    }

    fn take_chunk(&self, queried: &mut Queried) -> Option<u32> {
        let chunk = self.reserve(&queried.usage, &mut queried.resets, self.pool, &self.free)?;
        queried.chunks.push(chunk);
        Some(chunk)
    }

    fn reserve(&self, usage: &Usage, resets: &mut Vec<VkCommandBuffer>, pool: VkQueryPool, free: &Mutex<Vec<u32>>) -> Option<u32> {
        let Some(chunk) = free.lock().unwrap_or_else(|e| e.into_inner()).pop() else {
            if pool == self.pool {
                pengvin_probe::count!("card: timestamp query pool exhausted", 1);
            } else {
                pengvin_probe::count!("card: pipeline statistics pool exhausted", 1);
            }
            return None;
        };
        if let Usage::Title { family, .. } = *usage {
            let mut pools = self.resets.lock().unwrap_or_else(|e| e.into_inner());
            let Some(reset) = pools.entry(family).or_default().reserve(family, pool, chunk) else {
                free.lock().unwrap_or_else(|e| e.into_inner()).push(chunk);
                pengvin_probe::count!("card: no reset command for queries", 1);
                return None;
            };
            resets.push(reset);
        }
        unsafe { (self.reset)(self.device, pool, chunk * QUERIES, QUERIES) };
        Some(chunk)
    }

    fn stamp(&self, cmd: VkCommandBuffer, kind: Option<Command>) {
        self.stamp_detail(cmd, kind, |_| 0);
    }

    // single-view only (viewMask == 0): each vkCmdWriteTimestamp2 consumes one query slot
    fn stamp_detail(&self, cmd: VkCommandBuffer, kind: Option<Command>, detail: impl FnOnce(&mut Commands) -> u64) {
        let _cost = pengvin_probe::tally!("profiler: timestamps and command details");
        if self.destroyed.load(Ordering::Acquire) {
            return;
        }
        let query = {
            let mut lists = self.lists(cmd as u64);
            let Some(queried) = lists.get_mut(&(cmd as u64)) else {
                return;
            };
            // once a stamp is missed, a later one would add the missed command's time to its own
            if queried.closed {
                return;
            }
            if matches!(queried.usage, Usage::Unordered) || queried.unstamped > 0 {
                queried.unstamped += 1;
                return;
            }
            let index = queried.used;
            let chunk = match queried.chunks.get((index / QUERIES) as usize) {
                Some(&chunk) => Some(chunk),
                None if kind.is_none() || index > 0 => self.take_chunk(queried),
                None => None,
            };
            let Some(chunk) = chunk else {
                if kind.is_some() {
                    queried.unstamped += 1;
                }
                return;
            };
            if let Some(kind) = kind {
                let state = queried.bound.state(kind);
                queried.commands.packed.push(facts::pack(kind, state, queried.call));
                queried.commands.origins.push(pengvin_probe::origin());
                if queried.deep {
                    let value = detail(&mut queried.commands);
                    queried.commands.details.push(value);
                }
            }
            queried.used += 1;
            chunk * QUERIES + index % QUERIES
        };
        unsafe { (self.write)(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, self.pool, query) };
    }

    pub(super) fn tag(&self, cmd: VkCommandBuffer, call: u32) {
        if self.hints[shard(cmd as u64)].bare.load(Ordering::Relaxed) == cmd {
            return;
        }
        if let Some(queried) = self.lists(cmd as u64).get_mut(&(cmd as u64)) {
            queried.call = call;
        }
    }

    pub(super) fn ray_build(&self, cmd: VkCommandBuffer, build: facts::RayBuild) {
        if let Some(q) = self.lists(cmd as u64).get_mut(&(cmd as u64))
            && matches!(q.usage, Usage::Title { .. })
        {
            q.commands.builds.push(build);
        }
    }

    fn bind(&self, cmd: VkCommandBuffer, set: impl FnOnce(&mut Bound)) {
        if self.hints[shard(cmd as u64)].bare.load(Ordering::Relaxed) == cmd {
            return;
        }
        if let Some(queried) = self.lists(cmd as u64).get_mut(&(cmd as u64)) {
            set(&mut queried.bound);
            queried.bound.state = None;
        }
    }

    pub(super) fn ending(&self, cmd: VkCommandBuffer, list: u64) -> (u32, u32) {
        let mut lists = self.lists(cmd as u64);
        let Some(queried) = lists.get_mut(&(cmd as u64)).filter(|queried| queried.list == list) else {
            return (0, 0);
        };
        queried.closed = true;
        let commands = std::mem::take(&mut queried.commands);
        let counts = (commands.packed.len() as u32, queried.unstamped);
        if matches!(queried.usage, Usage::Title { .. }) && queried.used != 0 {
            queried.title = Some(Arc::new(Title {
                samples: std::mem::take(&mut queried.samples),
                chunks: std::mem::take(&mut queried.chunks),
                free: self.free.clone(),
                commands,
                resets: std::mem::take(&mut queried.resets),
            }));
        } else {
            drop(lists);
            commands.emit(list);
        }
        counts
    }

    pub(super) fn submitted(&self, cmd: VkCommandBuffer, list: u64) -> Option<Read> {
        let mut lists = self.lists(cmd as u64);
        let q = lists.get_mut(&(cmd as u64)).filter(|q| q.list == list && q.closed)?;
        let replay = std::mem::replace(&mut q.submitted, true);
        if q.used == 0 {
            return None;
        }
        let Usage::Title { owner, frame, .. } = q.usage else {
            return (!replay).then_some(Read::Host);
        };
        let title = q.title.clone()?;
        let (used, unstamped) = (q.used, q.unstamped);
        drop(lists);
        let id = if replay {
            // The reader joins a list to its first submission. Give each replay its own rows.
            let id = pengvin_probe::id();
            pengvin_probe::emit!(List { id, frame, driver: cmd as u64, owner });
            let stamped = title.commands.packed.len() as u32;
            pengvin_probe::emit!(Recorded { list: id, commands: stamped + unstamped, stamped, unstamped });
            for &build in &title.commands.builds {
                pengvin_probe::emit!(RayBuild { list: id, ..build });
            }
            id
        } else {
            list
        };
        title.commands.emit(id);
        Some(Read::Copy(id, used))
    }

    fn copies(&self, cmds: impl ExactSizeIterator<Item = VkCommandBuffer>) -> Option<QueryCopies> {
        if self.destroyed.load(Ordering::Acquire) {
            return None;
        }
        let end = cmds.len();
        let mut copies = QueryCopies { count: 0, groups: Vec::new(), runs: Vec::new() };
        let mut seen = std::collections::HashSet::with_capacity(end);
        let mut group = QueryGroup { before: end, offset: 0, ranges: Vec::new() };
        for (at, cmd) in cmds.enumerate() {
            let lists = self.lists(cmd as u64);
            let Some(q) = lists.get(&(cmd as u64)).filter(|q| q.closed) else { continue };
            let Some(title) = &q.title else { continue };
            // Copy and reset before the same recording can write these slots again.
            if !seen.insert(cmd) {
                group.before = at;
                copies.groups.push(group);
                group = QueryGroup { before: end, offset: copies.count * 8, ranges: Vec::new() };
                seen.clear();
                seen.insert(cmd);
            }
            copies.runs.push(QueryRun {
                title: title.clone(), after: at, recording: q.list, offset: copies.count, count: q.used, list: None,
            });
            copies.count += u64::from(q.used);
            for (i, &chunk) in title.chunks.iter().enumerate() {
                group.ranges.push((self.pool, chunk * QUERIES, (q.used - i as u32 * QUERIES).min(QUERIES), 8));
            }
            for samples in &title.samples {
                copies.count += samples.words() as u64;
                for (&chunk, indices) in samples.chunks.iter().zip(samples.indices.chunks(QUERIES as usize)) {
                    group.ranges.push((samples.pool, chunk * QUERIES, indices.len() as u32, (samples.width() as u64 + 1) * 8));
                }
            }
        }
        if group.ranges.is_empty() {
            return None;
        }
        copies.groups.push(group);
        Some(copies)
    }

    pub(super) fn pending(&self, cmd: u64, list: u64, late: bool) -> bool {
        if self.destroyed.load(Ordering::Acquire) {
            return false;
        }
        let mut lists = self.lists(cmd);
        let Some(queried) = lists.get_mut(&cmd).filter(|q| q.list == list && q.submitted && !q.read) else {
            return false;
        };
        let Some(ticks) = self.ticks(queried) else {
            if late {
                pengvin_probe::count!("card: timestamp lists still pending at deadline", 1);
            }
            return !late;
        };
        queried.read = true;
        drop(lists);
        pengvin_probe::emit!(Stamps { list, first: 0 }, &ticks);
        false
    }

    fn read(&self, first: u32, count: u32, pairs: &mut [u64]) -> bool {
        let flags = VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WITH_AVAILABILITY_BIT;
        let got = unsafe { (self.results)(self.device, self.pool, first, count, count as usize * 16, pairs.as_mut_ptr().cast(), 16, flags) };
        got == ffi::VK_SUCCESS && pairs[..2 * count as usize].chunks(2).all(|pair| pair[1] != 0)
    }

    fn done(&self, queried: &Queried) -> bool {
        let Some(last) = queried.used.checked_sub(1) else {
            return false;
        };
        queried.chunks.get((last / QUERIES) as usize).is_some_and(|&chunk| self.read(chunk * QUERIES + last % QUERIES, 1, &mut [0; 2]))
    }

    fn ticks(&self, queried: &Queried) -> Option<Vec<u64>> {
        if !self.done(queried) {
            return None;
        }
        let mut pairs = [0u64; 2 * QUERIES as usize];
        let mut ticks = Vec::with_capacity(queried.used as usize);
        for (at, &chunk) in queried.chunks.iter().enumerate() {
            let count = queried.used.saturating_sub(at as u32 * QUERIES).min(QUERIES);
            if !self.read(chunk * QUERIES, count, &mut pairs) {
                return None;
            }
            ticks.extend(pairs[..2 * count as usize].chunks(2).map(|pair| pair[0]));
        }
        for samples in &queried.samples {
            samples.host(self, queried.list);
        }
        Some(ticks)
    }
}

impl Commands {
    fn emit(&self, list: u64) {
        if !self.origins.is_empty() {
            pengvin_probe::emit!(Commands { list, first: 0 }, &self.packed);
            pengvin_probe::emit!(Origins { list, first: 0 }, &self.origins);
            if !self.details.is_empty() {
                pengvin_probe::emit!(Details { list, first: 0 }, &self.details);
                for &barrier in &self.barriers {
                    pengvin_probe::emit!(BarrierScope { list, ..barrier });
                }
            }
        }
    }
}

pub struct QueryCopies {
    pub count: u64,
    groups: Vec<QueryGroup>,
    pub runs: Vec<QueryRun>,
}

impl QueryCopies {
    pub fn has_statistics(&self) -> bool {
        self.runs.iter().any(|run| !run.title.samples.is_empty())
    }

    // A partial readback would expose unwritten staging memory. Replace the whole
    // batch's copies with the resets reserved while the lists were recorded.
    pub fn commands<T: Copy>(
        &self,
        cmds: &[T],
        mut tail: impl FnMut(&QueryGroup) -> Option<VkCommandBuffer>,
        info: impl Fn(VkCommandBuffer) -> T,
    ) -> (Vec<T>, bool) {
        let mut commands = Vec::with_capacity(cmds.len() + self.groups.len());
        let mut from = 0;
        for group in &self.groups {
            let Some(cmd) = tail(group) else {
                commands.clear();
                from = 0;
                for run in &self.runs {
                    commands.extend_from_slice(&cmds[from..=run.after]);
                    commands.extend(run.title.resets.iter().copied().map(&info));
                    from = run.after + 1;
                }
                commands.extend_from_slice(&cmds[from..]);
                return (commands, false);
            };
            commands.extend_from_slice(&cmds[from..group.before]);
            commands.push(info(cmd));
            from = group.before;
        }
        (commands, true)
    }
}

pub struct QueryRun {
    // The allocator can time out before the last submission completes.
    title: Arc<Title>,
    after: usize,
    recording: u64,
    offset: u64,
    count: u32,
    list: Option<u64>,
}

impl QueryRun {
    pub fn submitted(&mut self, recording: u64, list: u64, count: u32) -> bool {
        if self.recording != recording || self.count != count {
            return false;
        }
        self.list = Some(list);
        true
    }

    pub fn range(&self, size: u64) -> Option<(u64, usize, usize)> {
        let list = self.list?;
        let words = self.count as usize + self.title.samples.iter().map(Samples::words).sum::<usize>();
        if self.offset.checked_add(words as u64).is_none_or(|end| end > size / 8) {
            pengvin_probe::count!("card: timestamp readback out of bounds", 1);
            return None;
        }
        Some((list, self.offset as usize, words))
    }

    pub fn emit(&self, list: u64, words: &[u64]) {
        let (ticks, mut counts) = words.split_at(self.count as usize);
        pengvin_probe::emit!(Stamps { list, first: 0 }, ticks);
        for samples in &self.title.samples {
            let (values, rest) = counts.split_at(samples.words());
            samples.emit(list, &samples.indices, values);
            counts = rest;
        }
    }
}

pub struct QueryGroup {
    before: usize,
    offset: u64,
    ranges: Vec<(VkQueryPool, u32, u32, u64)>,
}

impl QueryGroup {
    /// # Safety
    /// Record outside rendering on the submitting graphics or compute queue. The destination
    /// must hold all the batch's timestamps and pipeline statistics in coherent, host-visible memory.
    pub unsafe fn record(&self, ctx: &VkContext, cmd: VkCommandBuffer, buffer: ffi::VkBuffer) {
        let mut offset = self.offset;
        for &(pool, first, count, stride) in &self.ranges {
            let availability = if stride > 8 { VK_QUERY_RESULT_WITH_AVAILABILITY_BIT } else { 0 };
            unsafe {
                (ctx.dev.cmd_copy_query_pool_results)(
                    cmd, pool, first, count, buffer, offset, stride,
                    VK_QUERY_RESULT_64_BIT | ffi::VK_QUERY_RESULT_WAIT_BIT | availability,
                );
            }
            offset += u64::from(count) * stride;
            // Reset orders the copy before the next write on this queue. Lane timelines
            // order executions on different queues, including their reset commands.
            unsafe { (ctx.dev.cmd_reset_query_pool)(cmd, pool, first, count) };
        }
        let memory = ffi::VkMemoryBarrier2 {
            sType: ffi::VK_STRUCTURE_TYPE_MEMORY_BARRIER_2,
            pNext: std::ptr::null(),
            srcStageMask: ffi::VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT,
            srcAccessMask: ffi::VK_ACCESS_2_TRANSFER_WRITE_BIT,
            dstStageMask: ffi::VK_PIPELINE_STAGE_2_HOST_BIT,
            dstAccessMask: ffi::VK_ACCESS_2_HOST_READ_BIT,
        };
        let dependency = ffi::VkDependencyInfo {
            sType: ffi::VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
            pNext: std::ptr::null(),
            dependencyFlags: 0,
            memoryBarrierCount: 1,
            pMemoryBarriers: &memory,
            bufferMemoryBarrierCount: 0,
            pBufferMemoryBarriers: std::ptr::null(),
            imageMemoryBarrierCount: 0,
            pImageMemoryBarriers: std::ptr::null(),
        };
        unsafe { (ctx.dev.cmd_pipeline_barrier2)(cmd, &dependency) };
    }
}

pub fn query_copies(cmds: impl ExactSizeIterator<Item = VkCommandBuffer>) -> Option<QueryCopies> {
    queries()?.1.copies(cmds)
}

fn queries() -> Option<(&'static Probe, &'static Queries)> {
    let probe = PROBE.get()?.as_ref()?;
    match &probe.stamper {
        Stamper::Queries(queries) => Some((probe, queries)),
        Stamper::Driver { .. } => None,
    }
}

static BIND_PIPELINE: AtomicUsize = AtomicUsize::new(0);
static BIND_SHADERS: AtomicUsize = AtomicUsize::new(0);
static ALLOCATE: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);
static DESTROY_POOL: AtomicUsize = AtomicUsize::new(0);

// a pipeline unbinds its bind point's shader objects, and a shader object the pipeline, as PengVIn's RADV keeps them
unsafe extern "system" fn bind_pipeline(cmd: VkCommandBuffer, point: u32, pipeline: u64) {
    let real: unsafe extern "system" fn(VkCommandBuffer, u32, u64) = unsafe { std::mem::transmute(BIND_PIPELINE.load(Ordering::Acquire)) };
    unsafe { real(cmd, point, pipeline) };
    if let Some((_, queries)) = queries() {
        queries.bind(cmd, |bound| match point {
            VK_PIPELINE_BIND_POINT_GRAPHICS => bound.graphics = [pipeline, 0, 0, 0, 0, 0, 0, 0],
            VK_PIPELINE_BIND_POINT_COMPUTE => bound.compute = [pipeline, 0],
            _ => {}
        });
    }
}

unsafe extern "system" fn bind_shaders(cmd: VkCommandBuffer, count: u32, stages: *const u32, shaders: *const u64) {
    let real: unsafe extern "system" fn(VkCommandBuffer, u32, *const u32, *const u64) = unsafe { std::mem::transmute(BIND_SHADERS.load(Ordering::Acquire)) };
    unsafe { real(cmd, count, stages, shaders) };
    let Some((_, queries)) = queries() else {
        return;
    };
    if count == 0 || stages.is_null() {
        return;
    }
    let stages = unsafe { std::slice::from_raw_parts(stages, count as usize) };
    let shader = |at: usize| if shaders.is_null() { 0 } else { unsafe { *shaders.add(at) } };
    queries.bind(cmd, |bound| {
        for (at, &stage) in stages.iter().enumerate() {
            if stage == VK_SHADER_STAGE_COMPUTE_BIT {
                bound.compute = [0, shader(at)];
            } else if let Some(slot) = GRAPHICS_STAGES.iter().position(|&known| known == stage) {
                bound.graphics[0] = 0;
                bound.graphics[1 + slot] = shader(at);
            }
        }
    });
}

fn track_allocated(pool: VkCommandPool, cmds: &[VkCommandBuffer]) {
    let mut pools = POOLS.lock().unwrap_or_else(|e| e.into_inner());
    pools.entry(pool).or_default().extend(cmds.iter().map(|&cmd| cmd as u64));
}

fn untrack_freed(pool: VkCommandPool, cmds: &[VkCommandBuffer], mut retire: impl FnMut(VkCommandBuffer)) {
    if let Some(held) = POOLS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&pool) {
        held.retain(|cmd| !cmds.contains(&(*cmd as VkCommandBuffer)));
    }
    for &cmd in cmds {
        retire(cmd);
    }
}

fn untrack_destroyed_pool(pool: VkCommandPool, mut retire: impl FnMut(VkCommandBuffer)) {
    let held = POOLS.lock().unwrap_or_else(|e| e.into_inner()).remove(&pool);
    for cmd in held.into_iter().flatten() {
        retire(cmd as VkCommandBuffer);
    }
}

fn retire_reset_pool(pool: VkCommandPool, mut retire: impl FnMut(VkCommandBuffer)) {
    let held = POOLS.lock().unwrap_or_else(|e| e.into_inner()).get(&pool).cloned();
    for cmd in held.into_iter().flatten() {
        retire(cmd as VkCommandBuffer);
    }
}

unsafe extern "system" fn allocate(device: VkDevice, info: *const VkCommandBufferAllocateInfo, cmds: *mut VkCommandBuffer) -> i32 {
    let real: PFN_vkAllocateCommandBuffers = unsafe { std::mem::transmute(ALLOCATE.load(Ordering::Acquire)) };
    let made = unsafe { real(device, info, cmds) };
    if made == 0 && !info.is_null() && !cmds.is_null() {
        let info = unsafe { &*info };
        if info.commandBufferCount > 0 {
            let made = unsafe { std::slice::from_raw_parts(cmds, info.commandBufferCount as usize) };
            track_allocated(info.commandPool, made);
        }
    }
    made
}

unsafe extern "system" fn free(device: VkDevice, pool: VkCommandPool, count: u32, cmds: *const VkCommandBuffer) {
    if count > 0 && !cmds.is_null() {
        let cmds = unsafe { std::slice::from_raw_parts(cmds, count as usize) };
        untrack_freed(pool, cmds, |cmd| {
            if let Some((probe, queries)) = queries() {
                queries.forget(probe, cmd);
            }
        });
    }
    let real: PFN_vkFreeCommandBuffers = unsafe { std::mem::transmute(FREE.load(Ordering::Acquire)) };
    unsafe { real(device, pool, count, cmds) };
}

unsafe extern "system" fn destroy_pool(device: VkDevice, pool: VkCommandPool, allocator: *const std::ffi::c_void) {
    untrack_destroyed_pool(pool, |cmd| {
        if let Some((probe, queries)) = queries() {
            queries.forget(probe, cmd);
        }
    });
    let real: PFN_vkDestroyCommandPool = unsafe { std::mem::transmute(DESTROY_POOL.load(Ordering::Acquire)) };
    unsafe { real(device, pool, allocator) };
}

static RESET_CMD: AtomicUsize = AtomicUsize::new(0);
static RESET_POOL: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn reset_cmd(cmd: VkCommandBuffer, flags: u32) -> i32 {
    let real: PFN_vkResetCommandBuffer = unsafe { std::mem::transmute(RESET_CMD.load(Ordering::Acquire)) };
    let result = unsafe { real(cmd, flags) };
    if result == 0 && let Some((probe, queries)) = queries() {
        queries.forget(probe, cmd);
    }
    result
}

unsafe extern "system" fn reset_pool(device: VkDevice, pool: VkCommandPool, flags: u32) -> i32 {
    let real: PFN_vkResetCommandPool = unsafe { std::mem::transmute(RESET_POOL.load(Ordering::Acquire)) };
    let result = unsafe { real(device, pool, flags) };
    if result == 0 {
        retire_reset_pool(pool, |cmd| {
            if let Some((probe, queries)) = queries() {
                queries.forget(probe, cmd);
            }
        });
    }
    result
}

macro_rules! stamping {
    (@detail $commands:ident Barrier $info:expr) => { unsafe { barrier::dependency(&*$info, $commands) } };
    (@detail $commands:ident $kind:ident) => { 0 };
    (@detail $commands:ident $kind:ident $value:expr) => { $value };
    ($( $kind:ident: $name:literal ( $( $arg:ident: $ty:ty ),* ) $( => $detail:expr )?; )*) => {
        pub(crate) fn stamping(name: &str, target: usize) -> usize {
            let hooked: Option<(&AtomicUsize, usize)> = match name {
                "vkCreateImage" if detail::track_images() => Some((&detail::CREATE, detail::create as *const () as usize)),
                "vkDestroyImage" if detail::track_images() => Some((&detail::DESTROY, detail::destroy as *const () as usize)),
                "vkCmdBeginQuery" => Some((&statistics::BEGIN, statistics::begin as *const () as usize)),
                "vkCmdEndQuery" => Some((&statistics::END, statistics::end as *const () as usize)),
                "vkCmdBindPipeline" => Some((&BIND_PIPELINE, bind_pipeline as *const () as usize)),
                "vkCmdBindShadersEXT" => Some((&BIND_SHADERS, bind_shaders as *const () as usize)),
                "vkAllocateCommandBuffers" => Some((&ALLOCATE, allocate as *const () as usize)),
                "vkFreeCommandBuffers" => Some((&FREE, free as *const () as usize)),
                "vkResetCommandBuffer" => Some((&RESET_CMD, reset_cmd as *const () as usize)),
                "vkResetCommandPool" => Some((&RESET_POOL, reset_pool as *const () as usize)),
                "vkDestroyCommandPool" => Some((&DESTROY_POOL, destroy_pool as *const () as usize)),
                _ => None,
            };
            if let Some((real, hook)) = hooked {
                real.store(target, Ordering::Release);
                return hook;
            }
            $(
                if name == $name {
                    static REAL: AtomicUsize = AtomicUsize::new(0);
                    unsafe extern "system" fn thunk(cmd: VkCommandBuffer, $( $arg: $ty ),*) {
                        let real: unsafe extern "system" fn(cmd: VkCommandBuffer, $( $arg: $ty ),*) = unsafe { std::mem::transmute(REAL.load(Ordering::Acquire)) };
                        let issue = || unsafe { real(cmd, $( $arg ),*) };
                        if let Some((_, queries)) = queries() {
                            queries.measure(cmd, Command::$kind, issue, |_commands| stamping!(@detail _commands $kind $( $detail )?));
                        } else {
                            issue();
                        }
                    }
                    REAL.store(target, Ordering::Release);
                    return thunk as *const () as usize;
                }
            )*
            target
        }
    };
}

stamping! {
    Draw: "vkCmdDraw" (a: u32, b: u32, c: u32, d: u32) => detail::draw(a, b);
    DrawIndexed: "vkCmdDrawIndexed" (a: u32, b: u32, c: u32, d: i32, e: u32) => detail::draw(a, b);
    DrawIndirect: "vkCmdDrawIndirect" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: u32, d: u32);
    DrawIndirect: "vkCmdDrawIndirectCount" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: ffi::VkBuffer, d: ffi::VkDeviceSize, e: u32, f: u32);
    DrawIndirect: "vkCmdDrawIndirectCountKHR" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: ffi::VkBuffer, d: ffi::VkDeviceSize, e: u32, f: u32);
    DrawIndirect: "vkCmdDrawIndirect2KHR" (a: *const c_void);
    DrawIndirect: "vkCmdDrawIndirectCount2KHR" (a: *const c_void);
    DrawIndexedIndirect: "vkCmdDrawIndexedIndirect" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: u32, d: u32);
    DrawIndexedIndirect: "vkCmdDrawIndexedIndirectCount" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: ffi::VkBuffer, d: ffi::VkDeviceSize, e: u32, f: u32);
    DrawIndexedIndirect: "vkCmdDrawIndexedIndirectCountKHR" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: ffi::VkBuffer, d: ffi::VkDeviceSize, e: u32, f: u32);
    DrawIndexedIndirect: "vkCmdDrawIndexedIndirect2KHR" (a: *const c_void);
    DrawIndexedIndirect: "vkCmdDrawIndexedIndirectCount2KHR" (a: *const c_void);
    Mesh: "vkCmdDrawMeshTasksEXT" (a: u32, b: u32, c: u32);
    Mesh: "vkCmdDrawMeshBatchPENGVIN" (a: u32, b: *const ffi::MeshBatchDraw, c: *const u32);
    Mesh: "vkCmdDrawMeshTablePENGVIN" (a: u32, b: *const u64, c: u32);
    MeshIndirect: "vkCmdDrawMeshTasksIndirectEXT" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: u32, d: u32);
    MeshIndirect: "vkCmdDrawMeshTasksIndirectCountEXT" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: ffi::VkBuffer, d: ffi::VkDeviceSize, e: u32, f: u32);
    MeshIndirect: "vkCmdDrawMeshTasksIndirect2EXT" (a: *const c_void);
    MeshIndirect: "vkCmdDrawMeshTasksIndirectCount2EXT" (a: *const c_void);
    Dispatch: "vkCmdDispatch" (a: u32, b: u32, c: u32) => detail::groups(a, b, c);
    DispatchIndirect: "vkCmdDispatchIndirect" (a: ffi::VkBuffer, b: ffi::VkDeviceSize);
    DispatchIndirect: "vkCmdDispatchIndirect2KHR" (a: *const c_void);
    Generated: "vkCmdExecuteGeneratedCommandsEXT" (a: u32, b: *const c_void);
    BuildStructure: "vkCmdBuildAccelerationStructuresKHR" (a: u32, b: *const ffi::VkAccelerationStructureBuildGeometryInfoKHR, c: *const *const ffi::VkAccelerationStructureBuildRangeInfoKHR);
    CopyStructure: "vkCmdCopyAccelerationStructureKHR" (a: *const ffi::VkCopyAccelerationStructureInfoKHR);
    CopyBuffer: "vkCmdCopyBuffer" (a: ffi::VkBuffer, b: ffi::VkBuffer, c: u32, d: *const ffi::VkBufferCopy)
        => unsafe { detail::copies(c, d, |r| r.size) };
    CopyBuffer: "vkCmdCopyMemoryKHR" (a: *const ffi::VkCopyDeviceMemoryInfo)
        => unsafe { detail::copies((*a).regionCount, (*a).regions, |r| r.src.size) };
    CopyImage: "vkCmdCopyImage" (a: ffi::VkImage, b: ffi::VkImageLayout, c: ffi::VkImage, d: ffi::VkImageLayout, e: u32, f: *const c_void);
    CopyImage: "vkCmdCopyImage2" (a: *const ffi::VkCopyImageInfo2)
        => unsafe { detail::copy_image(a) };
    CopyBufferImage: "vkCmdCopyBufferToImage" (a: ffi::VkBuffer, b: ffi::VkImage, c: ffi::VkImageLayout, d: u32, e: *const c_void);
    CopyBufferImage: "vkCmdCopyBufferToImage2" (a: *const ffi::VkCopyBufferToImageInfo2)
        => unsafe { detail::one((*a).regionCount, (*a).pRegions, |r| detail::buffer_image((*a).dstImage, r)) };
    CopyBufferImage: "vkCmdCopyMemoryToImageKHR" (a: *const ffi::VkCopyDeviceMemoryImageInfo) => unsafe { detail::memory_image(a) };
    CopyImageBuffer: "vkCmdCopyImageToBuffer" (a: ffi::VkImage, b: ffi::VkImageLayout, c: ffi::VkBuffer, d: u32, e: *const c_void);
    CopyImageBuffer: "vkCmdCopyImageToBuffer2" (a: *const ffi::VkCopyImageToBufferInfo2)
        => unsafe { detail::one((*a).regionCount, (*a).pRegions, |r| detail::buffer_image((*a).srcImage, r)) };
    CopyImageBuffer: "vkCmdCopyImageToMemoryKHR" (a: *const ffi::VkCopyDeviceMemoryImageInfo) => unsafe { detail::memory_image(a) };
    Fill: "vkCmdFillBuffer" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: ffi::VkDeviceSize, d: u32) => detail::bytes(c);
    Fill: "vkCmdFillMemoryKHR" (a: *const ffi::VkDeviceAddressRange, b: u32, c: u32) => detail::bytes(unsafe { (*a).size });
    Update: "vkCmdUpdateBuffer" (a: ffi::VkBuffer, b: ffi::VkDeviceSize, c: ffi::VkDeviceSize, d: *const c_void) => detail::bytes(c);
    Update: "vkCmdUpdateMemoryKHR" (a: *const ffi::VkDeviceAddressRange, b: u32, c: ffi::VkDeviceSize, d: *const c_void) => detail::bytes(c);
    ClearColor: "vkCmdClearColorImage" (a: ffi::VkImage, b: ffi::VkImageLayout, c: *const c_void, d: u32, e: *const ffi::VkImageSubresourceRange);
    ClearDepth: "vkCmdClearDepthStencilImage" (a: ffi::VkImage, b: ffi::VkImageLayout, c: *const c_void, d: u32, e: *const ffi::VkImageSubresourceRange);
    ClearAttachments: "vkCmdClearAttachments" (a: u32, b: *const ffi::VkClearAttachment, c: u32, d: *const ffi::VkClearRect)
        => unsafe { detail::one(c, d, detail::clear) };
    Resolve: "vkCmdResolveImage" (a: ffi::VkImage, b: ffi::VkImageLayout, c: ffi::VkImage, d: ffi::VkImageLayout, e: u32, f: *const ffi::VkImageResolve)
        => unsafe { detail::one(e, f, |r| detail::transfer(c, r.extent, r.dstSubresource)) };
    Blit: "vkCmdBlitImage2" (a: *const ffi::VkBlitImageInfo2) => unsafe { detail::one((*a).regionCount, (*a).pRegions, |r| detail::blit((*a).dstImage, r)) };
    Barrier: "vkCmdPipelineBarrier2" (a: *const ffi::VkDependencyInfo) => a;
    Barrier: "vkCmdPipelineBarrier2KHR" (a: *const ffi::VkDependencyInfo) => a;
}
