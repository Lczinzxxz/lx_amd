use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use pengvin_probe::{Mutex, MutexGuard};

use pengvin_linux::BackingHandle;
use pengvin_linux::mem::{Moving, Store};
use crate::um::binds;

use super::arena::{Arena, Batch, Card, CardHome, Grant, Place, PoolFile, PoolPage, Renewal, Seen, Stopped};
use super::backing::{self, Backing};
use super::feed::{self, Feed, View};
use super::ffi::*;
use super::host::TitleMemory;

const PAGE: u64 = 4096;

#[expect(clippy::large_enum_variant, reason = "one per device, and a box would add a load to every call")]
pub enum Provider {
    Driver(Driver),
    Arena(ArenaMemory),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardWaits {
    Ready(Vec<(VkSemaphore, u64)>),
    /// The feed's staging ring is full: drop any lane submit lock, wait for `(semaphore, value)`
    /// on the card, then re-acquire and retry.
    Wait(VkSemaphore, u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PagesFrom {
    pub fd: BackingHandle,
    /// The pages are buffers of the card driver's: one maps only from its first byte.
    pub card: bool,
}

pub(crate) type Hold<'a> = &'a dyn Fn(&[(u64, u64)]) -> Option<Moving>;

/// One [`Driver::move_remapped`]: the pages the driver moves now, as pool and offset, and the hold on their writes.
struct Remap<'a> {
    driver: &'a Driver,
    hold: Hold<'a>,
    pages: Vec<(u64, u64)>,
    moving: Option<Moving>,
}

/// The driver's [`PFN_vkUnifiedMemoryMovingPENGVIN`].
unsafe extern "system" fn remap(user: *mut c_void, count: u32, updates: *const VkUnifiedMemoryUpdatePENGVIN, moved: VkBool32) -> VkBool32 {
    // SAFETY: `move_remapped` gave its own `Remap` for the time of the call, on this thread, and the driver its updates.
    let (remap, updates) = unsafe { (&mut *user.cast::<Remap<'_>>(), std::slice::from_raw_parts(updates, count as usize)) };
    if moved == 0 {
        remap.pages.clear();
        remap.pages.extend(updates.iter().filter(|op| op.result == VK_INCOMPLETE).map(|op| (op.pool, op.offset)));
        remap.moving = (remap.hold)(&remap.pages);
        return remap.moving.is_some().into();
    }
    if let Some(moving) = remap.moving.take() {
        let (driver, pages) = (remap.driver, &remap.pages);
        moving.show(|k| pages.get(k).and_then(|&(pool, offset)| driver.map_offset(pool, offset)));
    }
    VK_TRUE
}

#[derive(Clone, Copy)]
pub(crate) enum PageAction {
    Reserve { at: u64 },
    Move { pool: u64, card: bool },
    Release { pool: u64 },
    Restore { pool: u64, card: bool },
}

impl PageAction {
    pub(crate) fn update(self, offset: u64, size: u64) -> VkUnifiedMemoryUpdatePENGVIN {
        let (pool, operation, card) = match self {
            Self::Reserve { at } => (at, VK_UNIFIED_MEMORY_RESERVE_PENGVIN, false),
            Self::Move { pool, card } => (pool, VK_UNIFIED_MEMORY_MOVE_PENGVIN, card),
            Self::Release { pool } => (pool, VK_UNIFIED_MEMORY_RELEASE_PENGVIN, false),
            Self::Restore { pool, card } => (pool, VK_UNIFIED_MEMORY_RESTORE_PENGVIN, card),
        };
        VkUnifiedMemoryUpdatePENGVIN {
            pool, offset, size, operation, card: card.into(), result: VK_NOT_READY, _pad: 0,
        }
    }
}

impl Provider {
    pub(crate) fn transfer_buffer(&self, at: u64, len: u64) -> Option<(VkBuffer, u64)> {
        let Self::Driver(driver) = self else { return None };
        let get = driver.control.buffer?;
        let (mut buffer, mut offset) = (0, 0);
        let result = unsafe { get(driver.device, at, len, &mut buffer, &mut offset) };
        (result == VK_SUCCESS && buffer != 0).then_some((buffer, offset))
    }

    pub(crate) fn window(&self) -> Option<PFN_vkCreateUnifiedMemoryWindowPENGVIN> {
        let Self::Driver(driver) = self else { return None };
        driver.control.window
    }

    pub(super) fn image_levels(&self) -> Option<PFN_vkGetUnifiedMemoryLevelsPENGVIN> {
        let Self::Driver(driver) = self else { return None };
        driver.control.levels
    }

    pub(super) fn memory_wait(&self) -> Option<PFN_vkCmdWaitUnifiedMemoryPENGVIN> {
        let Self::Driver(driver) = self else { return None };
        driver.control.wait
    }

    pub(super) fn queues_bindings(&self) -> bool {
        match self {
            Self::Driver(driver) => driver.control.queue.is_some(),
            Self::Arena(_) => true,
        }
    }

    /// The driver keeps a move in order with the card's work, so no queue has to be idle for one.
    pub(crate) fn ordered_moves(&self) -> bool {
        matches!(self, Self::Driver(d) if d.control.flags & VK_UNIFIED_MEMORY_ORDERED_MOVES_PENGVIN != 0) || self.maps_anew()
    }

    /// Addresses of the title's space where the card shows nothing of ours. NVIDIA's kernel driver, the one whose pages
    /// map anew when they move, keeps 4 to 4.5 GiB of every address space for its firmware. The cell before them stays
    /// empty too: NVK sends reads from right below them elsewhere, as one that runs over the edge loses the card.
    pub(crate) fn kept_by_kernel(&self) -> Option<std::ops::Range<usize>> {
        self.remapped_moves().map(|_| (4 << 30) - super::super::um::CELL..(9 << 29))
    }

    /// Whether a page that moved maps from another offset.
    pub(crate) fn maps_anew(&self) -> bool {
        self.remapped_moves().is_some()
    }

    fn remapped_moves(&self) -> Option<(&Driver, PFN_vkMoveUnifiedMemoryPENGVIN)> {
        let Self::Driver(driver) = self else { return None };
        (driver.control.flags & VK_UNIFIED_MEMORY_REMAPPED_MOVES_PENGVIN != 0)
            .then_some(driver)
            .zip(driver.control.moves)
    }

    pub(crate) fn queues_moves(&self) -> bool {
        matches!(self, Self::Driver(d) if d.control.flags & VK_UNIFIED_MEMORY_QUEUED_MOVES_PENGVIN != 0)
    }

    /// `hold` keeps the CPU from writing the pages, given as pool and offset, where they map anew when they moved.
    pub(crate) fn move_pages(&self, anchor: VkDeviceMemory, updates: &mut [VkUnifiedMemoryUpdatePENGVIN], hold: Hold<'_>) {
        if let Some((driver, moves)) = self.remapped_moves() {
            driver.move_remapped(moves, updates, hold);
        } else if let Self::Driver(driver) = self
            && let Some(update) = driver.control.update
        {
            let result = unsafe { update(driver.device, updates.len() as u32, updates.as_mut_ptr()) };
            if result != VK_SUCCESS {
                for op in updates {
                    op.result = result;
                }
            }
        } else {
            for op in updates {
                let action = PageAction::Move { pool: op.pool, card: op.card != 0 };
                op.result = self.change(anchor, action, op.offset, op.size);
            }
        }
    }

    pub(crate) fn change(&self, anchor: VkDeviceMemory, action: PageAction, offset: u64, size: u64) -> VkResult {
        match self {
            Self::Driver(driver) => driver.change(anchor, action, offset, size),
            Self::Arena(memory) => answer(memory.arena.span(), action, size),
        }
    }

    pub(crate) fn bind(
        &self,
        entries: &[binds::Bind],
        stopped: Stopped<'_>,
    ) -> Result<(), (usize, VkResult)> {
        match self {
            Self::Driver(driver) => driver.bind(entries, stopped),
            Self::Arena(memory) => bind(&memory.arena, &memory.ram, entries, stopped),
        }
    }

    pub(crate) fn make_pages(
        &self,
        grain: u64,
        bytes: u64,
        card: bool,
        pool: &mut u64,
    ) -> VkResult {
        match self {
            Self::Driver(driver) => unsafe {
                (driver.pages.make)(driver.device, grain, bytes, VkBool32::from(card), pool)
            },
            Self::Arena(memory) => memory.make_pool(grain, bytes, card, pool),
        }
    }

    /// The card memory that is `pool`, where it has a home there.
    pub(crate) fn card_home(&self, pool: u64) -> Option<CardHome> {
        match self {
            Self::Driver(_) => None,
            Self::Arena(memory) => memory.ram().pools.get(&pool)?.home,
        }
    }

    /// See [`ArenaMemory::show_from_host`]. The driver maps every heap itself.
    pub(crate) fn show_from_host(&self, pool: Option<u64>, at: u64, len: u64) -> Result<bool, VkResult> {
        match self {
            Self::Driver(_) => Ok(false),
            Self::Arena(memory) => memory.show_from_host(pool, at, len),
        }
    }

    pub(crate) fn pages(
        &self,
        pool: u64,
        first: u32,
        pages: &mut [VkUnifiedMemoryPagePENGVIN],
    ) -> VkResult {
        match self {
            Self::Driver(driver) => unsafe {
                (driver.pages.get)(
                    driver.device,
                    pool,
                    first,
                    pages.len() as u32,
                    pages.as_mut_ptr(),
                )
            },
            Self::Arena(memory) => memory.ram().pages(pool, first, pages),
        }
    }

    pub(crate) fn free_pages(&self, pool: u64, bound: &mut u32) -> VkResult {
        match self {
            Self::Driver(driver) => unsafe { (driver.pages.free)(driver.device, pool, bound) },
            Self::Arena(memory) => memory.free_pages(pool, bound),
        }
    }

    pub(crate) fn stored(&self, pool: u64, store: Store) {
        if let Self::Arena(memory) = self {
            memory.ram().stored(pool, store);
        }
    }

    pub fn card_waits(&self, lanes: feed::Lanes<'_>) -> Result<CardWaits, VkResult> {
        match self {
            Self::Driver(_) => Ok(CardWaits::Ready(self.standing_waits())),
            Self::Arena(memory) => memory.card_waits(lanes),
        }
    }

    /// What `card_waits` would hand a submission without flushing the feed: the last bind and the last copy.
    pub fn standing_waits(&self) -> Vec<(VkSemaphore, u64)> {
        match self {
            Self::Driver(driver) => driver.wait().into_iter().collect(),
            Self::Arena(memory) => memory.standing_waits(),
        }
    }

    pub(crate) fn drm_fd(&self) -> Option<BackingHandle> {
        let Self::Driver(driver) = self else { return None };
        (driver.pages.drm_fd >= 0).then_some(driver.pages.drm_fd as BackingHandle)
    }

    pub(crate) fn pages_from(&self, pool: u64) -> Option<PagesFrom> {
        match self {
            Self::Driver(driver) => Some(PagesFrom {
                fd: driver.pages.drm_fd as BackingHandle,
                card: true,
            }),
            Self::Arena(memory) => memory.ram().pools.get(&pool).map(|pool| PagesFrom {
                fd: backing::raw(&pool.fd),
                card: false,
            }),
        }
    }

    #[cfg(windows)]
    pub(crate) fn let_go(&self, range: std::ops::Range<usize>) {
        if let Self::Arena(memory) = self {
            memory.let_go(range);
        }
    }

    /// The memory of `pool`, if the driver maps it for the title.
    #[cfg(windows)]
    pub(crate) fn placed(&self, pool: u64) -> Option<std::sync::Arc<super::placed::Memory>> {
        let Self::Arena(memory) = self else { return None };
        match memory.ram().pools.get(&pool)?.seen.as_deref()? {
            Seen::Title(memory) => Some(memory.clone()),
            Seen::Ours(_) => None,
        }
    }

    pub(crate) fn memory_fd(&self, memory: VkDeviceMemory, fd: &mut BackingHandle) -> VkResult {
        match self {
            Self::Driver(driver) => driver.memory_fd(memory, fd),
            Self::Arena(_) => VK_ERROR_FEATURE_NOT_PRESENT,
        }
    }

    pub fn title_memory(&self) -> TitleMemory {
        match self {
            Self::Driver(_) => TitleMemory::Identity,
            Self::Arena(memory) if memory.arena.table().is_some() => TitleMemory::Segmented { size: memory.arena.span() },
            Self::Arena(memory) if memory.arena.identity() => TitleMemory::Identity,
            Self::Arena(memory) => TitleMemory::Rebased {
                base: memory.arena.base(),
                size: memory.arena.span(),
            },
        }
    }

    pub fn arena(&self) -> Option<&Arena> {
        match self {
            Self::Driver(_) => None,
            Self::Arena(memory) => Some(&memory.arena),
        }
    }

    pub fn claim(&self, at: u64, end: u64) {
        if let Self::Arena(memory) = self
            && let Some(feed) = &memory.feed
        {
            feed.claim(at, end);
            memory.arena.invalidate_feed();
        }
    }

    pub fn card_wrote(&self, at: u64, bytes: &[u8]) -> Result<u64, VkResult> {
        match self {
            Self::Driver(_) => Ok(0),
            Self::Arena(memory) => memory.card_wrote(at, bytes),
        }
    }

    pub fn card_wrote_batch(&self, spans: &[(u64, &[u8])]) -> Vec<Result<u64, VkResult>> {
        match self {
            Self::Driver(_) => vec![Ok(0); spans.len()],
            Self::Arena(memory) => memory.card_wrote_batch(spans),
        }
    }

    pub fn announce(&self, at: u64, end: u64) {
        if let Self::Arena(memory) = self {
            memory.announce(at, end);
        }
    }

    pub fn wrote_unseen(&self, store: Store, offset: u64, len: u64) {
        let Self::Arena(memory) = self else {
            return;
        };
        let pool = memory.ram().stores.get(&store).copied();
        if let Some(pool) = pool
            && let Some(feed) = &memory.feed
        {
            feed.wrote_pool(pool, offset, len);
            memory.arena.invalidate_feed();
        }
    }

    pub fn feed_snapshot(&self) -> Option<super::feed::FeedSnapshot> {
        match self {
            Self::Driver(_) => None,
            Self::Arena(memory) => memory.feed.as_ref().map(Feed::snapshot),
        }
    }

    /// Bytes the feed has copied to the card.
    pub(crate) fn feed_bytes(&self) -> u64 {
        match self {
            Self::Driver(_) => 0,
            Self::Arena(memory) => memory.feed.as_ref().map_or(0, |feed| feed.counts().2.bytes),
        }
    }
}

pub type Lacks = (&'static CStr, &'static str);

const PATCHED_RADV: &str = "the patched RADV (see 'Patched Mesa' in README.md)";

pub struct Driver {
    device: VkDevice,
    set_tag: Option<PFN_vkSetDebugUtilsObjectTagEXT>,
    control: VkUnifiedMemoryControlPENGVIN,
    semaphore: AtomicU64,
    completed_by: AtomicU64,
    bind: PFN_vkBindUnifiedMemoryPENGVIN,
    pages: UnifiedMemoryPages,
    memory_fd: Option<PFN_vkGetMemoryFdKHR>,
}

impl Driver {
    pub fn new(
        device: VkDevice,
        set_tag: Option<PFN_vkSetDebugUtilsObjectTagEXT>,
        bind: Option<PFN_vkBindUnifiedMemoryPENGVIN>,
        pages: Option<UnifiedMemoryPages>,
        control: Option<VkUnifiedMemoryControlPENGVIN>,
        memory_fd: Option<PFN_vkGetMemoryFdKHR>,
    ) -> Result<Self, Lacks> {
        let control = control.unwrap_or(VkUnifiedMemoryControlPENGVIN {
            flags: VK_UNIFIED_MEMORY_DEVICE_VIEWS_PENGVIN,
            ..Default::default()
        });
        if control.update.is_none() && set_tag.is_none() {
            return Err((c"vkSetDebugUtilsObjectTagEXT", "VK_EXT_debug_utils"));
        }
        if control.flags & VK_UNIFIED_MEMORY_DEVICE_VIEWS_PENGVIN != 0 && memory_fd.is_none() {
            return Err((c"vkGetMemoryFdKHR", "VK_KHR_external_memory_fd"));
        }
        Ok(Self {
            device,
            control,
            semaphore: AtomicU64::new(0),
            completed_by: AtomicU64::new(0),
            set_tag,
            bind: bind.ok_or((c"vkBindUnifiedMemoryPENGVIN", PATCHED_RADV))?,
            pages: pages.ok_or((c"vkMakeUnifiedMemoryPagesPENGVIN", PATCHED_RADV))?,
            memory_fd,
        })
    }

    pub(super) fn device_views(&self) -> bool {
        self.control.flags & VK_UNIFIED_MEMORY_DEVICE_VIEWS_PENGVIN != 0
    }

    fn wait(&self) -> Option<(VkSemaphore, u64)> {
        if self.control.window.is_some() && let Some(queue) = self.control.queue {
            let mut signal = VkUnifiedMemoryPointPENGVIN::default();
            let result = unsafe {
                queue(self.device, 0, std::ptr::null(), 0, std::ptr::null(), &mut signal, std::ptr::null_mut())
            };
            if result == VK_SUCCESS {
                if signal.value != 0 {
                    pengvin_probe::emit!(UnifiedPoint { batch: 0, semaphore: signal.semaphore, value: signal.value, signal: false });
                }
                return (signal.value != 0).then_some((signal.semaphore, signal.value));
            }
        }
        let value = self.completed_by.load(Ordering::Acquire);
        (value != 0).then(|| (self.semaphore.load(Ordering::Relaxed), value))
    }

    /// Where the page at `offset` of `pool` maps now. `None` where there is none.
    fn map_offset(&self, pool: u64, offset: u64) -> Option<u64> {
        let mut page = VkUnifiedMemoryPagePENGVIN::default();
        let first = (offset / crate::um::GRAIN) as u32;
        let got = unsafe { (self.pages.get)(self.device, pool, first, 1, &mut page) };
        (got == VK_SUCCESS && page.present != 0).then_some(page.mapOffset)
    }

    fn move_remapped(&self, moves: PFN_vkMoveUnifiedMemoryPENGVIN, updates: &mut [VkUnifiedMemoryUpdatePENGVIN], hold: Hold<'_>) {
        for op in updates.iter_mut() {
            op.operation = VK_UNIFIED_MEMORY_MOVE_REMAPPED_PENGVIN;
        }
        let mut user = Remap { driver: self, hold, pages: Vec::new(), moving: None };
        let result = unsafe { moves(self.device, updates.len() as u32, updates.as_mut_ptr(), remap, (&raw mut user).cast()) };
        if result != VK_SUCCESS {
            for op in updates {
                op.result = result;
            }
        }
    }

    fn change(&self, memory: VkDeviceMemory, action: PageAction, offset: u64, size: u64) -> VkResult {
        if let Some(update) = self.control.update {
            let mut request = action.update(offset, size);
            let result = unsafe { update(self.device, 1, &mut request) };
            return if result == VK_SUCCESS { request.result } else { result };
        }
        let Some(set_tag) = self.set_tag else { return VK_ERROR_FEATURE_NOT_PRESENT };
        let (address, operation, card) = match action {
            PageAction::Reserve { at } => (at, VK_MEMORY_ALIAS_SPACE_BIT_RADV | VK_MEMORY_ALIAS_IDENTITY_BIT_RADV, false),
            PageAction::Move { pool, card } => (pool, VK_MEMORY_ALIAS_PLACE_BIT_RADV, card),
            PageAction::Release { pool } => (pool, VK_MEMORY_ALIAS_GIVE_BIT_RADV, false),
            PageAction::Restore { pool, card } => (pool, VK_MEMORY_ALIAS_TAKE_BIT_RADV, card),
        };
        let mut out = std::ptr::null_mut();
        let request = VkUmTagRADV {
            offset,
            size,
            pAddress: address as *mut _,
            aliasSize: 0,
            protection: operation | if card { VK_MEMORY_ALIAS_CARD_BIT_RADV } else { 0 },
            unmap: 0,
            ppData: &raw mut out,
        };
        let info = VkDebugUtilsObjectTagInfoEXT {
            sType: VK_STRUCTURE_TYPE_DEBUG_UTILS_OBJECT_TAG_INFO_EXT,
            pNext: std::ptr::null(),
            objectType: VK_OBJECT_TYPE_DEVICE_MEMORY,
            objectHandle: memory,
            tagName: VK_UM_TAG_RADV,
            tagSize: size_of::<VkUmTagRADV>(),
            pTag: (&raw const request).cast(),
        };
        unsafe { set_tag(self.device, &info) }
    }

    fn bind(&self, batch: &[binds::Bind], stopped: Stopped<'_>) -> Result<(), (usize, VkResult)> {
        let entries: Vec<_> = batch.iter().map(|entry| {
            let mut out = VkUnifiedMemoryBindPENGVIN {
                address: entry.at,
                size: entry.len,
                ..Default::default()
            };
            if let binds::Source::Pages { name, offset, shadow } = entry.source {
                out.pool = name.id();
                out.offset = offset;
                if matches!(name, binds::Name::Memory(_)) {
                    out.flags |= VK_UNIFIED_MEMORY_BIND_DEVICE_MEMORY_BIT_PENGVIN;
                }
                if shadow == binds::Shadow::Zero {
                    out.flags |= VK_UNIFIED_MEMORY_BIND_NO_SHADOW_BIT_PENGVIN;
                }
            }
            out
        }).collect();
        let mut failed = 0u32;
        if let Some(queue) = self.control.queue {
            let mut result = VK_ERROR_INITIALIZATION_FAILED;
            stopped(&mut |lanes| {
                let waits: Vec<_> = lanes.iter().map(|&(semaphore, value)| {
                    VkUnifiedMemoryPointPENGVIN { semaphore, value }
                }).collect();
                let mut signal = VkUnifiedMemoryPointPENGVIN::default();
                let began = pengvin_probe::raw_ns();
                result = unsafe {
                    queue(self.device, entries.len() as u32, entries.as_ptr(), waits.len() as u32,
                          waits.as_ptr(), &mut signal, &mut failed)
                };
                if pengvin_probe::attached() && !entries.is_empty() {
                    super::probe::memory::unified(began, result, &entries, &waits, Some(signal));
                }
                if result == VK_SUCCESS && signal.value != 0 {
                    self.semaphore.store(signal.semaphore, Ordering::Relaxed);
                    self.completed_by.fetch_max(signal.value, Ordering::Release);
                }
            }).map_err(|e| (0, e))?;
            return if result == VK_SUCCESS { Ok(()) } else { Err((failed as usize, result)) };
        }
        let began = pengvin_probe::raw_ns();
        let result = unsafe {
            (self.bind)(
                self.device,
                entries.len() as u32,
                entries.as_ptr(),
                VK_UNIFIED_MEMORY_EFFECT_NOW_PENGVIN,
                &mut failed,
            )
        };
        if pengvin_probe::attached() && !entries.is_empty() {
            super::probe::memory::unified(began, result, &entries, &[], None);
        }
        if result == VK_SUCCESS {
            Ok(())
        } else {
            Err((failed as usize, result))
        }
    }

    fn memory_fd(&self, memory: VkDeviceMemory, fd: &mut BackingHandle) -> VkResult {
        let info = VkMemoryGetFdInfoKHR {
            sType: VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR,
            pNext: std::ptr::null(),
            memory,
            handleType: VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        };
        let Some(get) = self.memory_fd else { return VK_ERROR_FEATURE_NOT_PRESENT };
        let mut got = -1;
        let made = unsafe { get(self.device, &info, &mut got) };
        *fd = got as BackingHandle;
        made
    }
}

struct Pool {
    fd: Arc<Backing>,
    start: u64,
    bytes: u64,
    grain: u64,
    /// The pool's file mapped whole, for a pool the card reads in place.
    seen: Option<Arc<Seen>>,
    home: Option<CardHome>,
}

pub(super) struct Ranges<T>(pub(super) BTreeMap<u64, (u64, T)>);

impl<T> Default for Ranges<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T: Copy + Eq> Ranges<T> {
    fn touching(&self, start: u64, end: u64) -> impl Iterator<Item = (u64, u64, T)> + '_ {
        self.0.range(..end).rev()
            .take_while(move |&(_, &(to, _))| to > start)
            .map(|(&from, &(to, shows))| (from, to, shows))
    }

    pub(super) fn over(&self, start: u64, end: u64) -> Vec<(u64, u64, T)> {
        let mut parts: Vec<_> = self.touching(start, end)
            .map(|(from, to, shows)| (from.max(start), to.min(end), shows))
            .collect();
        parts.reverse();
        parts
    }

    pub(super) fn remove(&mut self, start: u64, end: u64) {
        let over: Vec<_> = self.touching(start, end).map(|(from, _, _)| from).collect();
        for from in over {
            let Some((to, shows)) = self.0.remove(&from) else {
                continue;
            };
            if from < start {
                self.0.insert(from, (start, shows));
            }
            if to > end {
                self.0.insert(end, (to, shows));
            }
        }
    }

    fn insert(&mut self, start: u64, end: u64, shows: T) {
        self.remove(start, end);
        self.0.insert(start, (end, shows));
    }

    pub(super) fn insert_coalesced(&mut self, mut start: u64, mut end: u64, shows: T) {
        self.remove(start, end);
        if let Some((&prev_from, &(prev_to, prev_shows))) = self.0.range(..start).next_back()
            && prev_to == start
            && prev_shows == shows
        {
            self.0.remove(&prev_from);
            start = prev_from;
        }
        if let Some(&(next_to, next_shows)) = self.0.get(&end)
            && next_shows == shows
        {
            self.0.remove(&end);
            end = next_to;
        }
        self.0.insert(start, (end, shows));
    }

    fn at(&self, addr: u64) -> Option<(u64, u64, T)> {
        let (&from, &(to, shows)) = self.0.range(..=addr).next_back()?;
        (to > addr).then_some((from, to, shows))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Source {
    pool: u64,
    delta: u64,
}

#[derive(Default)]
struct Shown {
    /// The pools the card reads from RAM, where the title shows them.
    hosts: Vec<View>,
    /// [`Arena::shared`].
    shared: bool,
    made: u64,
    /// The file stays open while any of this arena's pools can be mapped.
    backing: Option<Arc<Backing>>,
    end: u64,
    cpu_generation: u64,
    card_generation: u64,
    card: Ranges<Source>,
    /// The card memory each bound address is in, and that memory's offset less the address.
    pieces: Ranges<(VkDeviceMemory, u64)>,
    /// Bytes of the pieces bound after the bind that published `card` and `pieces`.
    piece_bytes: u64,
    stores: HashMap<Store, u64>,
    window: Option<PoolWindow>,
    /// The memory of the pools the card reads in place, by pool.
    in_place: HashMap<u64, Place>,
    /// Those of them that are card memory of ours ([`ArenaMemory::lend`]), named by its handle.
    lent: std::collections::HashSet<VkDeviceMemory>,
    /// Offsets in those pools an address on the card shows from a copy instead: a card page of
    /// two sources. Only these are watched.
    copied: HashMap<u64, Ranges<()>>,
    pools: HashMap<u64, Pool>,
    last_pool: Cell<Option<(u64, u64, u64)>>,
}

// Pool offsets only grow, even after free. Beyond this prefix reads fall back to pread.
const POOL_WINDOW: usize = 1 << 40;

/// Windows maps each pool whole instead: a section cannot grow.
#[cfg(windows)]
struct PoolWindow {
    base: usize,
    mapped: u64,
    backed: Vec<Cell<u64>>,
}

#[cfg(windows)]
impl PoolWindow {
    fn forget(&self, _: &Pool) {}

    fn backed(&self, _: u64) -> bool {
        false
    }
}

#[cfg(unix)]
struct PoolWindow {
    base: usize,
    reserved: usize,
    mapped: u64,
    backed: Vec<Cell<u64>>,
}

#[cfg(unix)]
impl PoolWindow {
    fn reserve() -> Option<Self> {
        let base = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                POOL_WINDOW,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
                -1,
                0,
            )
        };
        if base == libc::MAP_FAILED {
            return None;
        }
        if (base as usize) < pengvin_linux::mem::SPACE.end {
            unsafe { libc::munmap(base, POOL_WINDOW) };
            return None;
        }
        Some(Self {
            base: base as usize,
            reserved: POOL_WINDOW,
            mapped: 0,
            backed: Vec::new(),
        })
    }

    fn extend(&mut self, pool: &Pool) {
        let end = pool.start + pool.bytes;
        if pool.start != self.mapped || end > POOL_WINDOW as u64 {
            return;
        }
        let target = (self.base + pool.start as usize) as *mut _;
        // SAFETY: make has grown the file through end. Only replace the next page-aligned
        // part of our reservation, never a range already published to readers.
        let result = unsafe {
            libc::mmap(
                target,
                pool.bytes as usize,
                libc::PROT_READ,
                libc::MAP_SHARED | libc::MAP_FIXED,
                backing::raw(&pool.fd),
                pool.start as libc::off_t,
            )
        };
        if result == target {
            self.mapped = end;
            self.backed.resize_with((end / PAGE).div_ceil(64) as usize, Default::default);
            return;
        }
        pool_file_error("mmap", VK_ERROR_MEMORY_MAP_FAILED);
        // MAP_FIXED may have removed the reservation before failing. Never replace
        // a mapping another thread acquired in that gap.
        let restored = unsafe {
            libc::mmap(
                target,
                pool.bytes as usize,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE
                    | libc::MAP_FIXED_NOREPLACE,
                -1,
                0,
            )
        };
        if restored != target {
            // The kernel may have kept the old reservation. Release only the known tail
            // and keep Drop away from the uncertain range.
            if end < POOL_WINDOW as u64 {
                unsafe { libc::munmap((self.base + end as usize) as *mut _, POOL_WINDOW - end as usize) };
            }
            self.reserved = pool.start as usize;
        }
    }

    fn forget(&self, pool: &Pool) {
        let mut page = pool.start / PAGE;
        let end = (pool.start + pool.bytes).min(self.mapped) / PAGE;
        while page < end {
            let bits = &self.backed[(page / 64) as usize];
            let count = (64 - page % 64).min(end - page);
            let mask = (u64::MAX >> (64 - count)) << (page % 64);
            bits.set(bits.get() & !mask);
            page += count;
        }
    }

    // Only free can punch holes. Cache positive probes until then.
    fn backed(&self, start: u64) -> bool {
        let page = start / PAGE;
        let bits = &self.backed[(page / 64) as usize];
        let bit = 1 << (page % 64);
        if bits.get() & bit == 0 {
            let at = (self.base + start as usize) as *mut _;
            let mut resident = 0;
            // SAFETY: this is one aligned page in the mapped prefix, so mincore writes one byte.
            if unsafe { libc::mincore(at, PAGE as usize, &mut resident) } != 0 || resident & 1 == 0 {
                return false;
            }
            bits.set(bits.get() | bit);
        }
        true
    }
}

#[cfg(unix)]
impl Drop for PoolWindow {
    fn drop(&mut self) {
        if self.reserved != 0 {
            unsafe { libc::munmap(self.base as *mut _, self.reserved) };
        }
    }
}

fn view((at, end, source): (u64, u64, Source)) -> View {
    View {
        at,
        end,
        pool: source.pool,
        delta: source.delta,
    }
}

impl Shown {
    /// The parts of `entry` the card does not read in place.
    fn from_copies(&self, entry: (u64, u64, Source)) -> Vec<(u64, u64, Source)> {
        let (mut from, to, source) = entry;
        let Some(&own) = self.in_place.get(&source.pool) else {
            return vec![entry];
        };
        let mut out = Vec::new();
        for (at, end, piece) in self.pieces.over(from, to) {
            if piece == (own.memory, own.start.wrapping_add(source.delta)) {
                if from < at {
                    out.push((from, at, source));
                }
                from = end;
            }
        }
        if from < to {
            out.push((from, to, source));
        }
        out
    }

    fn bound(&mut self, binds: &[super::arena::Bind], pieces: u64) {
        self.piece_bytes = pieces;
        for bind in binds {
            self.card_generation += 1;
            match bind.piece {
                Some(piece) => self.pieces.insert_coalesced(
                    bind.at,
                    bind.at + bind.size,
                    (piece.memory, piece.offset.wrapping_sub(bind.at)),
                ),
                None => self.pieces.remove(bind.at, bind.at + bind.size),
            }
            if bind.piece.is_some() && !self.in_place.is_empty() {
                self.watch_copied(bind.at, bind.at + bind.size);
            }
        }
    }

    /// Pages of pools read in place that `at..end` now shows from a copy are watched from here on.
    fn watch_copied(&mut self, at: u64, end: u64) {
        let copies = self.card.over(at, end).into_iter().flat_map(|entry| self.from_copies(entry));
        for (from, to, source) in copies.collect::<Vec<_>>() {
            if !self.in_place.contains_key(&source.pool) {
                continue;
            }
            let (low, high) = (from.wrapping_add(source.delta), to.wrapping_add(source.delta));
            let copied = self.copied.entry(source.pool).or_default();
            if copied.over(low, high).iter().map(|&(low, high, ())| high - low).sum::<u64>() < high - low {
                copied.insert_coalesced(low, high, ());
                self.cpu_generation += 1;
            }
        }
    }

    fn update_card(&mut self, updates: &[(u64, u64, Option<Source>)]) {
        for &(at, end, source) in updates {
            match source {
                Some(source) => self.card.insert(at, end, source),
                None => self.card.remove(at, end),
            }
            self.card_generation += 1;
        }
    }
}

impl Shown {
    fn cpu_of(&self, rows: Vec<pengvin_linux::mem::Row>) -> Vec<View> {
        let mut out = Vec::new();
        for row in rows {
            let pengvin_linux::mem::Source::Store { store, offset } = row.source else {
                continue;
            };
            let Some(&pool) = self.stores.get(&store) else {
                continue;
            };
            if self.hosts.iter().any(|host| host.pool == pool) {
                continue;
            }
            let (at, end) = (row.range.start as u64, row.range.end as u64);
            let delta = offset.wrapping_sub(at);
            if !self.in_place.contains_key(&pool) {
                out.push(View { at, end, pool, delta });
            } else if let Some(copied) = self.copied.get(&pool) {
                let parts = copied.over(offset, offset + (end - at)).into_iter();
                out.extend(parts.map(|(from, to, ())| View { at: from.wrapping_sub(delta), end: to.wrapping_sub(delta), pool, delta }));
            }
        }
        out
    }
}

impl feed::Title for Shown {
    fn cpu_generation(&self) -> Option<(u64, u64)> {
        Some((self.cpu_generation, pengvin_linux::mem::Table::store_generation()))
    }

    fn card_generation(&self) -> Option<u64> {
        Some(self.card_generation)
    }

    /// Every row of the table's that maps a pool's pages, whatever its access: a page the CPU
    /// wrote before it lost its write access is listed all the same.
    fn cpu(&self) -> Vec<View> {
        self.cpu_of(pengvin_linux::mem::rows())
    }

    fn cpu_since(&self, stores: u64) -> Option<Vec<(std::ops::Range<u64>, Vec<View>)>> {
        let parts = pengvin_linux::mem::transact(|table| table.rows_since(stores))?;
        Some(parts.into_iter().map(|(at, rows)| (at.start as u64..at.end as u64, self.cpu_of(rows))).collect())
    }

    fn card(&self, at: u64, end: u64) -> Vec<View> {
        let mut out: Vec<View> = Vec::new();
        for entry in self.card.over(at, end).into_iter().flat_map(|entry| self.from_copies(entry)) {
            let next = view(entry);
            match out.last_mut() {
                Some(last)
                    if last.end == next.at && last.pool == next.pool && last.delta == next.delta =>
                {
                    last.end = next.end;
                }
                _ => out.push(next),
            }
        }
        out
    }

    fn read(&self, pool: u64, offset: u64, out: &mut [u8]) -> Result<bool, VkResult> {
        let Some(pool) = self.pools.get(&pool) else {
            return Ok(false);
        };
        let offset = pool.file_range(offset, out.len())?;
        if let Some(seen) = &pool.seen {
            let at = seen.at().ok_or(VK_ERROR_MEMORY_MAP_FAILED)?;
            // SAFETY: `file_range` keeps the read inside the mapping; the title may write it as
            // we read, as it may a file's pages under `pread`.
            unsafe { std::ptr::copy_nonoverlapping((at + offset as usize) as *const u8, out.as_mut_ptr(), out.len()) };
            return Ok(true);
        }
        #[cfg(windows)]
        return Err(VK_ERROR_MEMORY_MAP_FAILED);
        #[cfg(unix)]
        read_full(out, offset, |out, offset| {
            let offset = libc::off_t::try_from(offset)
                .ok()
                .ok_or_else(|| std::io::Error::from_raw_os_error(libc::EOVERFLOW))?;
            let got = unsafe {
                libc::pread(
                    backing::raw(&pool.fd),
                    out.as_mut_ptr().cast(),
                    out.len(),
                    offset,
                )
            };
            if got < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(got as usize)
            }
        })
        .map(|()| true)
    }

    fn changed_page_run(
        &self,
        pool: u64,
        offset: u64,
        max_pages: usize,
    ) -> Result<feed::PageRun, VkResult> {
        let (pool_start, pool_bytes) = if let Some((id, start, bytes)) = self.last_pool.get()
            && id == pool
        {
            (start, bytes)
        } else {
            let Some(made) = self.pools.get(&pool) else {
                return Ok(feed::PageRun::Missing);
            };
            self.last_pool.set(Some((pool, made.start, made.bytes)));
            (made.start, made.bytes)
        };
        if offset
            .checked_add(PAGE)
            .is_none_or(|end| end > pool_bytes)
        {
            return Err(VK_ERROR_MEMORY_MAP_FAILED);
        }
        let start = pool_start + offset;
        if self.in_place.contains_key(&pool)
            && let Some(seen) = self.pools.get(&pool).and_then(|made| made.seen.as_ref())
        {
            return Ok(feed::PageRun::Direct {
                ptr: (seen.at().ok_or(VK_ERROR_MEMORY_MAP_FAILED)? + start as usize) as *const u8,
                pages: max_pages.min(((pool_bytes - offset) / PAGE) as usize).max(1),
            });
        }
        let Some(window) = &self.window else {
            return Ok(feed::PageRun::Fallback);
        };
        if !aligned(start) || start >= window.mapped || !window.backed(start) {
            return Ok(feed::PageRun::Fallback);
        }
        let pool_avail = ((pool_bytes - offset) / PAGE) as usize;
        let win_avail = ((window.mapped - start) / PAGE) as usize;
        let cap = max_pages.min(pool_avail).min(win_avail).max(1);
        let mut pages = 1usize;
        while pages < cap {
            let page_idx = (start / PAGE) + pages as u64;
            let word_idx = (page_idx / 64) as usize;
            let bit_idx = (page_idx % 64) as u32;
            let bits = window.backed[word_idx].get();
            if bit_idx == 0 && bits == u64::MAX {
                pages = (pages + 64).min(cap);
                continue;
            }
            let shifted = bits >> bit_idx;
            if shifted == 0 {
                break;
            }
            let ones = shifted.trailing_ones() as usize;
            pages = (pages + ones).min(cap);
            if bit_idx as usize + ones < 64 {
                break;
            }
        }
        Ok(feed::PageRun::Direct {
            ptr: (window.base + start as usize) as *const u8,
            pages,
        })
    }

    fn read_changed(&self, pool: u64, offset: u64, out: &mut [u8]) -> Result<bool, VkResult> {
        use std::sync::atomic::{AtomicU64, Ordering};

        let Some(made) = self.pools.get(&pool) else {
            return Ok(false);
        };
        let start = made.file_range(offset, out.len())?;
        if made.seen.is_some() {
            return self.read(pool, offset, out);
        }
        let Some(window) = &self.window else {
            return self.read(pool, offset, out);
        };
        if out.len() != PAGE as usize
            || !aligned(start)
            || start >= window.mapped
            || !window.backed(start)
        {
            return self.read(pool, offset, out);
        }
        let src = (window.base + start as usize) as *const AtomicU64;
        for (i, dst) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            // SAFETY: The held closure locks Shown for the read. Free punches holes under
            // that same lock, and the mapped prefix never shrinks. Each aligned x86-64
            // load samples both 4-byte words once while the title writes via another VMA.
            let word = unsafe { (*src.add(i)).load(Ordering::Relaxed) };
            dst.copy_from_slice(&word.to_ne_bytes());
        }
        Ok(true)
    }

    fn write_pool(&self, pool: u64, offset: u64, bytes: &[u8]) -> Result<bool, VkResult> {
        let Some(pool) = self.pools.get(&pool) else {
            return Ok(false);
        };
        #[cfg_attr(windows, expect(unused_mut, reason = "advanced by pwrite"))]
        let (mut bytes, mut offset) = (bytes, pool.file_range(offset, bytes.len())?);
        if let Some(seen) = &pool.seen {
            let at = seen.at().ok_or(VK_ERROR_MEMORY_MAP_FAILED)?;
            // SAFETY: as in `read`.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (at + offset as usize) as *mut u8, bytes.len()) };
            return Ok(true);
        }
        #[cfg(windows)]
        if !bytes.is_empty() {
            return Err(VK_ERROR_MEMORY_MAP_FAILED);
        }
        #[cfg(unix)]
        while !bytes.is_empty() {
            let at = libc::off_t::try_from(offset).ok().ok_or(VK_ERROR_MEMORY_MAP_FAILED)?;
            let put = unsafe {
                libc::pwrite(backing::raw(&pool.fd), bytes.as_ptr().cast(), bytes.len(), at)
            };
            match put {
                0 => return Err(VK_ERROR_MEMORY_MAP_FAILED),
                put if put > 0 => {
                    offset += put as u64;
                    bytes = &bytes[put as usize..];
                }
                _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
                _ => return Err(VK_ERROR_MEMORY_MAP_FAILED),
            }
        }
        Ok(true)
    }

    fn sparse_run(&self, pool: u64, offset: u64, end: u64) -> Option<(bool, u64)> {
        let pool = self.pools.get(&pool)?;
        if offset >= end || end > pool.bytes || pool.seen.is_some() {
            return Some((false, end));
        }
        self.file_run(pool, offset, end)
    }

    fn piece_of(&self, page: u64) -> Option<(u64, u64)> {
        let (_, _, (memory, delta)) = self.pieces.at(page)?;
        Some((memory, page.wrapping_add(delta)))
    }

    fn piece_run(&self, page: u64) -> Option<(u64, u64, u64)> {
        let (_, to, (memory, delta)) = self.pieces.at(page)?;
        Some((to, memory, delta))
    }

    fn piece_bytes(&self) -> u64 {
        self.piece_bytes
    }
}

impl Shown {
    /// Every pool is mapped whole there, so this is not reached.
    #[cfg(windows)]
    fn file_run(&self, _: &Pool, _: u64, end: u64) -> Option<(bool, u64)> {
        Some((false, end))
    }

    /// Whether the file has pages from `offset` on, and how far that holds.
    #[cfg(unix)]
    fn file_run(&self, pool: &Pool, offset: u64, end: u64) -> Option<(bool, u64)> {
        let Ok(file_start) = libc::off_t::try_from(pool.start + offset) else {
            return Some((false, end));
        };
        // SAFETY: `pool.fd` is an open memfd owned by `self.pools`; every other reader/writer on
        // this fd uses positional `pread`/`pwrite` or `mmap`, so moving the fd's file offset with
        // `lseek(SEEK_DATA/SEEK_HOLE)` while holding the `Shown` lock cannot race with them.
        let found = unsafe { libc::lseek(backing::raw(&pool.fd), file_start, libc::SEEK_DATA) };
        if found < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENXIO) {
                return Some((true, end));
            }
            return Some((false, end));
        }
        let found = found as u64;
        if found >= pool.start + end {
            return Some((true, end));
        }
        let data_at = (found.saturating_sub(pool.start) & !(PAGE - 1)).clamp(offset, end);
        if data_at > offset {
            return Some((true, data_at));
        }
        // SAFETY: same as above (`pool.fd` is valid and all other accesses are positional/`mmap`).
        let hole = unsafe { libc::lseek(backing::raw(&pool.fd), file_start, libc::SEEK_HOLE) };
        if hole < 0 {
            return Some((false, end));
        }
        let hole = hole as u64;
        if hole >= pool.start + end {
            return Some((false, end));
        }
        let min_end = offset.saturating_add(PAGE).min(end);
        let hole_at = (hole.saturating_sub(pool.start) & !(PAGE - 1)).clamp(min_end, end);
        Some((false, hole_at))
    }
}

#[cfg_attr(windows, allow(dead_code, reason = "tests"))]
fn read_full(
    mut out: &mut [u8],
    mut offset: u64,
    mut read: impl FnMut(&mut [u8], u64) -> std::io::Result<usize>,
) -> Result<(), VkResult> {
    while !out.is_empty() {
        match read(out, offset) {
            Ok(0) => return Err(VK_ERROR_MEMORY_MAP_FAILED),
            Ok(got) => {
                offset += got as u64;
                out = &mut out[got..];
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(VK_ERROR_MEMORY_MAP_FAILED),
        }
    }
    Ok(())
}

impl Pool {
    /// Feed offsets are relative to the pool even though CPU mappings use file offsets.
    fn file_range(&self, offset: u64, len: usize) -> Result<u64, VkResult> {
        if offset
            .checked_add(len as u64)
            .is_none_or(|end| end > self.bytes)
        {
            return Err(VK_ERROR_MEMORY_MAP_FAILED);
        }
        Ok(self.start + offset)
    }
}

impl Shown {
    fn make(&mut self, grain: u64, bytes: u64, pool: &mut u64) -> VkResult {
        if !grain.is_power_of_two() || grain < PAGE || bytes == 0 || !aligned(bytes) {
            return VK_ERROR_MEMORY_MAP_FAILED;
        }
        #[cfg(windows)]
        {
            // A section maps from multiples of 64 KiB: each pool has its own, of whole ones.
            let made = backing::anonymous(bytes.next_multiple_of(64 << 10)).ok().and_then(|file| {
                let seen = Seen::of(&file, 0, bytes)?;
                Some(Pool { fd: Arc::new(file), start: 0, bytes, grain, seen: Some(Arc::new(seen)), home: None })
            });
            let Some(made) = made else {
                return pool_file_error("CreateFileMapping", VK_ERROR_OUT_OF_HOST_MEMORY);
            };
            self.made += 1;
            self.pools.insert(self.made, made);
            *pool = self.made;
            VK_SUCCESS
        }
        #[cfg(unix)]
        self.make_in_file(grain, bytes, pool)
    }

    #[cfg(unix)]
    fn make_in_file(&mut self, grain: u64, bytes: u64, pool: &mut u64) -> VkResult {
        use std::os::fd::{AsRawFd, FromRawFd};
        // Each pool is imported as it lies in the file, in whole card pages.
        let bytes = if self.shared { bytes.next_multiple_of(super::arena::PAGE) } else { bytes };
        let Some(end) = self
            .end
            .checked_add(bytes)
            .and_then(|end| libc::off_t::try_from(end).ok())
        else {
            return VK_ERROR_OUT_OF_HOST_MEMORY;
        };
        if self.backing.is_none() {
            let fd = unsafe { libc::memfd_create(c"pengvin-pools".as_ptr(), libc::MFD_CLOEXEC) };
            if fd < 0 {
                return pool_file_error("memfd_create", VK_ERROR_OUT_OF_HOST_MEMORY);
            }
            self.backing = Some(Arc::new(unsafe { Backing::from_raw_fd(fd) }));
        }
        let fd = self.backing.as_ref().unwrap();
        if unsafe { libc::ftruncate(fd.as_raw_fd(), end) } != 0 {
            return pool_file_error("ftruncate", VK_ERROR_OUT_OF_HOST_MEMORY);
        }
        let made = Pool {
            fd: fd.clone(),
            start: self.end,
            bytes,
            grain,
            seen: None,
            home: None,
        };
        self.end = end as u64;
        self.made += 1;
        if made.start == 0 {
            self.window = PoolWindow::reserve();
        }
        if let Some(window) = &mut self.window {
            window.extend(&made);
        }
        self.pools.insert(self.made, made);
        *pool = self.made;
        VK_SUCCESS
    }

    /// A pool at `place`, whose file is `fd`, mapped as `seen`; its number.
    fn make_in_place(&mut self, grain: u64, bytes: u64, place: Place, fd: Arc<Backing>, seen: Arc<Seen>) -> u64 {
        self.made += 1;
        self.pools.insert(self.made, Pool { fd, start: place.start, bytes, grain, seen: Some(seen), home: None });
        self.in_place.insert(self.made, place);
        self.made
    }

    /// A closed store's number may be reused: the last pool told of it is the one it stores.
    fn stored(&mut self, pool: u64, store: Store) {
        if self.pools.contains_key(&pool) && self.stores.insert(store, pool) != Some(pool) {
            self.cpu_generation += 1;
        }
    }

    fn shown(&self, pool: u64, grain: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.card
            .0
            .iter()
            .filter(move |(_, (_, source))| source.pool == pool)
            .map(move |(&from, &(to, source))| {
                let offset = from.wrapping_add(source.delta);
                (offset / grain, (offset + (to - from) - 1) / grain)
            })
    }

    fn pages(&self, pool: u64, first: u32, pages: &mut [VkUnifiedMemoryPagePENGVIN]) -> VkResult {
        let Some(made) = self.pools.get(&pool) else {
            return VK_ERROR_MEMORY_MAP_FAILED;
        };
        let (first, end) = (u64::from(first), u64::from(first) + pages.len() as u64);
        if end > made.bytes.div_ceil(made.grain) {
            return VK_ERROR_MEMORY_MAP_FAILED;
        }
        for (index, page) in (first..).zip(pages.iter_mut()) {
            let offset = index * made.grain;
            *page = VkUnifiedMemoryPagePENGVIN {
                mapOffset: made.start + offset,
                size: made.grain.min(made.bytes - offset),
                present: 1,
                bound: 0,
            };
        }
        for (low, high) in self.shown(pool, made.grain) {
            for index in low.max(first)..(high + 1).min(end) {
                pages[(index - first) as usize].bound += 1;
            }
        }
        VK_SUCCESS
    }

    /// Without `punch` the pool's pages stay in the file for whoever still holds them.
    fn free(&mut self, pool: u64, bound: &mut u32, punch: bool) -> VkResult {
        let Some(made) = self.pools.get(&pool) else {
            return VK_ERROR_MEMORY_MAP_FAILED;
        };
        if let Some(page) = self
            .shown(pool, made.grain)
            .map(|(low, _)| low)
            .min()
        {
            *bound = page as u32;
            return VK_ERROR_MEMORY_MAP_FAILED;
        }
        // The table has closed this pool's CPU mappings, and the card shows none of it.
        // Drop only its pages; neighbours in the same file must keep their bytes.
        #[cfg(windows)]
        let (_, discard) = (punch, 0);
        #[cfg(unix)]
        let discard = if punch && made.seen.is_none() {
            unsafe {
                libc::fallocate(
                    backing::raw(&made.fd),
                    libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
                    made.start as libc::off_t,
                    made.bytes as libc::off_t,
                )
            }
        } else {
            0
        };
        if discard != 0 {
            return pool_file_error("fallocate(PUNCH_HOLE)", VK_ERROR_MEMORY_MAP_FAILED);
        }
        if made.seen.is_some() {
            self.in_place.remove(&pool);
            self.copied.remove(&pool);
        } else if let Some(window) = &self.window {
            window.forget(made);
        }
        self.last_pool.set(None);
        let stores = self.stores.len();
        self.stores.retain(|_, named| *named != pool);
        if self.stores.len() != stores {
            self.cpu_generation += 1;
        }
        self.pools.remove(&pool);
        VK_SUCCESS
    }
}

fn pool_file_error(call: &str, result: VkResult) -> VkResult {
    use std::sync::atomic::{AtomicU64, Ordering};
    static FAILURES: AtomicU64 = AtomicU64::new(0);
    let error = std::io::Error::last_os_error();
    let failures = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
    if failures.is_power_of_two() {
        tracing::warn!(call, %error, errno = error.raw_os_error(), failures, "arena pool backing failed");
    }
    result
}

/// The title's memory on a host whose driver does not map it.
pub struct ArenaMemory<
    C: Card = super::arena::VkCard,
    U: feed::Copies = feed::VkCopies,
    W: feed::Watch = feed::Dirty,
> {
    arena: Arena<C>,
    ram: Mutex<Shown>,
    /// What copies the title's RAM to the card; none where the card reads that RAM itself.
    feed: Option<Feed<U, W>>,
}

impl<C: Card, U: feed::Copies, W: feed::Watch> ArenaMemory<C, U, W> {
    pub fn new(mut arena: Arena<C>, feed: impl Into<Option<Feed<U, W>>>) -> Self {
        let feed = feed.into();
        arena.copies = feed.as_ref().map(Feed::point);
        let ram = Shown { shared: arena.shared(), ..Shown::default() };
        Self {
            arena,
            ram: Mutex::new(ram),
            feed,
        }
    }

    fn ram(&self) -> MutexGuard<'_, Shown> {
        self.ram.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// With `card`, the pool also gets card memory of its own where the card can home it.
    fn make_pages(&self, grain: u64, bytes: u64, card: bool, pool: &mut u64) -> VkResult {
        let result = self.ram().make(grain, bytes, pool);
        if result == VK_SUCCESS
            && card
            && let Some(home) = self.arena.make_home(*pool, bytes)
            && let Some(made) = self.ram().pools.get_mut(pool)
        {
            made.home = Some(home);
        }
        result
    }

    /// [`Shown::free`], and what the card has of the pool in shared mode once it is done with it.
    fn drop_pool(&self, pool: u64, bound: &mut u32, punch: bool) -> VkResult {
        let (freed, shared) = {
            let mut ram = self.ram();
            (ram.free(pool, bound, punch), ram.shared)
        };
        if freed == VK_SUCCESS {
            self.arena.pool_freed(pool);
            if shared {
                self.arena.free_pool(pool);
            }
        }
        freed
    }

    fn card_wrote(&self, at: u64, bytes: &[u8]) -> Result<u64, VkResult> {
        let held = |then: &mut dyn FnMut(&dyn feed::Title)| then(&*self.ram());
        let Some(feed) = &self.feed else { return Ok(0) };
        let result = feed.card_wrote(at, bytes, &held);
        self.arena.invalidate_feed();
        result
    }

    fn card_wrote_batch(&self, spans: &[(u64, &[u8])]) -> Vec<Result<u64, VkResult>> {
        let held = |then: &mut dyn FnMut(&dyn feed::Title)| then(&*self.ram());
        let Some(feed) = &self.feed else { return vec![Ok(0); spans.len()] };
        let results = feed.card_wrote_batch(spans, &held);
        if results.iter().any(|r| !matches!(r, Ok(0))) {
            self.arena.invalidate_feed();
        }
        results
    }

    fn announce(&self, at: u64, end: u64) {
        self.arena.invalidate(feed::Change::Announced { at, end });
    }

    fn card_waits(&self, lanes: feed::Lanes<'_>) -> Result<CardWaits, VkResult> {
        self.arena.retire_done();
        let Some(feed) = &self.feed else {
            // Nothing reads them: they are taken so that they do not pile up.
            self.arena.changes();
            return Ok(CardWaits::Ready(self.arena.wait().into_iter().collect()));
        };
        // The changes are read before the bind, so the copies wait for the binds that made them.
        let bind = std::cell::Cell::new(None);
        let changes = || {
            let changes = self.arena.changes();
            let wait = self.arena.wait();
            bind.set(wait);
            (changes, wait)
        };
        let held = |then: &mut dyn FnMut(&dyn feed::Title)| then(&*self.ram());
        match feed.flush(&changes, lanes, &held)? {
            feed::Flushed::Ready(fed) => Ok(CardWaits::Ready(
                bind.get().into_iter().chain(fed).collect(),
            )),
            feed::Flushed::Wait(sem, val) => Ok(CardWaits::Wait(sem, val)),
        }
    }

    fn standing_waits(&self) -> Vec<(VkSemaphore, u64)> {
        self.arena.wait().into_iter().chain(self.feed.as_ref().and_then(Feed::wait)).collect()
    }
}

impl ArenaMemory {
    /// True once the card reads and writes `pool`, which the title shows whole
    /// at `at`, in RAM from the arena's hole there. Where that fails the arena fills the hole and
    /// holds the heap on the card like the rest: false.
    fn show_from_host(&self, pool: Option<u64>, at: u64, len: u64) -> Result<bool, VkResult> {
        let end = at.checked_add(len).ok_or(VK_ERROR_FEATURE_NOT_PRESENT)?;
        let shown = |host: &View| Some(host.pool) == pool && host.at == at && host.end == end;
        if self.ram().hosts.iter().any(shown) {
            return Ok(true);
        }
        let Err(result) = pool.ok_or(VK_ERROR_MEMORY_MAP_FAILED).and_then(|pool| self.read_from_host(pool, at, len)) else {
            return Ok(true);
        };
        tracing::warn!(result, at = format_args!("{at:#x}"), "a heap could not be read from RAM; the card holds it");
        let pieces = self.arena.fill_hole(at, len)?;
        if let Some(feed) = &self.feed {
            feed.arena_grew(pieces);
        }
        Ok(false)
    }

    /// A pool shown from RAM is taken back from the card first, and released once the lanes
    /// finish what they were given before, submits under way included; its part of the hole is
    /// then free for the next. Where the lanes' progress cannot be read it is held until the
    /// device goes.
    fn free_pages(&self, pool: u64, bound: &mut u32) -> VkResult {
        let host = self.ram().hosts.iter().find(|host| host.pool == pool).map(|host| host.at);
        // A heap the card reads from RAM keeps its pages until the card is done with it.
        let mut punch = true;
        if let Some(at) = host {
            let after = match crate::console_side::active_points() {
                Ok(after) => Some(after),
                Err(result) => {
                    tracing::warn!(result, at = format_args!("{at:#x}"), "a freed heap is held until the device goes: the lanes' progress is unknown");
                    None
                }
            };
            let file = self.ram().pools.get(&pool).map(|made| (made.fd.clone(), made.start));
            if self.arena.hide_from_host(at, after, file) {
                punch = false;
            } else {
                tracing::warn!(at = format_args!("{at:#x}"), "a heap read from RAM was not shown to the card");
            }
            let mut ram = self.ram();
            ram.hosts.retain(|host| host.pool != pool);
            ram.cpu_generation += 1;
        }
        self.drop_pool(pool, bound, punch)
    }

    /// Whether the card reads and writes all of `at..at + len` in the pages the CPU maps there, no copy of them between.
    pub(crate) fn shown_in_place(&self, at: u64, len: u64) -> bool {
        let Some(end) = at.checked_add(len) else { return false };
        let ram = self.ram();
        let mut shown = 0;
        for entry in ram.card.over(at, end) {
            if !ram.in_place.contains_key(&entry.2.pool) || !ram.from_copies(entry).is_empty() {
                return false;
            }
            shown += entry.1 - entry.0;
        }
        len != 0 && shown == len
    }

    /// Pages in card memory the CPU writes all the time are read in place from here on, so the
    /// feed is left the ones it seldom writes. Off the submitting threads: it waits for the lanes.
    pub(crate) fn settle(&self, stopped: Stopped<'_>) {
        const AT_ONCE: usize = 4096;
        let Some(feed) = &self.feed else { return };
        let hot = feed.take_hot();
        // (Diagnosis) PENGVIN_HOT_LIST=<file>: each such page: its pool, that pool's bytes, the offset, the title's address.
        static LIST: std::sync::LazyLock<Option<Mutex<std::fs::File>>> = std::sync::LazyLock::new(|| {
            std::env::var_os("PENGVIN_HOT_LIST").and_then(|at| std::fs::File::create(at).ok()).map(Mutex::new)
        });
        if let Some(list) = LIST.as_ref().filter(|_| !hot.is_empty()) {
            use std::io::Write;
            let told = self.ram();
            let mut text = String::new();
            for &(pool, offset) in &hot {
                let at = told.card.0.iter().find_map(|(&from, &(to, source))| {
                    let start = from.wrapping_add(source.delta);
                    (source.pool == pool && (start..start + (to - from)).contains(&offset)).then(|| offset - start + from)
                });
                let at = at.unwrap_or(0);
                let bytes = told.in_place.get(&pool).map_or(0, |place| place.bytes);
                text += &format!("{pool} {bytes:#x} {offset:#x} {at:#x}\n");
            }
            drop(told);
            let _ = list.lock().unwrap_or_else(|e| e.into_inner()).write_all(text.as_bytes());
        }
        for hot in hot.chunks(AT_ONCE) {
            let pages: Vec<PoolPage> = hot.iter().map(|&(pool, offset)| PoolPage { pool, offset }).collect();
            let moved = self.arena.to_ram(&pages, stopped, |binds, pieces| {
                let mut told = self.ram();
                told.bound(binds, pieces);
                for page in &pages {
                    if let Some(copied) = told.copied.get_mut(&page.pool) {
                        copied.remove(page.offset, page.offset + self.arena.page());
                    }
                }
                told.cpu_generation += 1;
            });
            match moved {
                Ok(_) => tracing::info!(pages = pages.len(), "arena: pages the CPU keeps writing are read in place"),
                Err(result) => tracing::warn!(result, "arena: pages could not be moved to RAM"),
            }
        }
    }

    /// The card memory `pool` is by itself, where the driver mapped it at the title's address.
    pub(crate) fn own_card_memory(&self, pool: u64) -> Option<VkDeviceMemory> {
        let told = self.ram();
        let made = told.pools.get(&pool)?;
        #[cfg(windows)]
        let own = matches!(made.seen.as_deref(), Some(Seen::Title(_)));
        #[cfg(unix)]
        let own = made.seen.is_some() && false;
        told.in_place.get(&pool).filter(|_| own).map(|place| place.memory)
    }

    /// How much `pool`, such a one, is needed on a full card ([`crate::um::resting`]).
    pub(crate) fn need(&self, device: VkDevice, pool: u64, level: u32) -> bool {
        let Some(memory) = self.own_card_memory(pool) else { return false };
        self.arena.with_memory(memory, || {
            // SAFETY: the arena keeps the memory meanwhile.
            unsafe { crate::um::resting::need(device, memory, level) }
        })
    }

    /// The card reads these pages of pools it is fed, `(pool, page)`, from the RAM they are in, and their copies go.
    pub(crate) fn pages_rest(&self, pages: &[(u64, u64)]) -> bool {
        let pages: Vec<PoolPage> = pages.iter().map(|&(pool, page)| PoolPage { pool, offset: page * self.arena.page() }).collect();
        let moved = self.arena.to_ram(&pages, &crate::console_side::lanes_stopped, |binds, pieces| {
            let mut told = self.ram();
            told.bound(binds, pieces);
            for page in &pages {
                if let Some(copied) = told.copied.get_mut(&page.pool) {
                    copied.remove(page.offset, page.offset + self.arena.page());
                }
            }
            told.cpu_generation += 1;
        });
        if let Err(result) = moved {
            tracing::warn!(result, "arena: pages nobody reads could not leave the card");
        }
        moved.is_ok()
    }

    /// They get copies on the card again; those the card has no room for yet stay in RAM, and this returns them.
    pub(crate) fn pages_back(&self, pages: &[(u64, u64)]) -> Vec<(u64, u64)> {
        let pages: Vec<PoolPage> = pages.iter().map(|&(pool, page)| PoolPage { pool, offset: page * self.arena.page() }).collect();
        let moved = self.arena.to_card(&pages, &crate::console_side::lanes_stopped, |binds, pieces| self.ram().bound(binds, pieces));
        if let Err(result) = moved {
            tracing::warn!(result, "arena: pages could not come back to the card");
        }
        let page = self.arena.page();
        pages.iter().filter(|&&at| self.arena.reads_in_place(at)).map(|at| (at.pool, at.offset / page)).collect()
    }

    /// The title wants the range for memory of another kind than card memory it was shown there: the addresses
    /// let go of that now, not when they have been idle, and it is freed.
    #[cfg(windows)]
    pub(crate) fn let_go(&self, range: std::ops::Range<usize>) {
        let idle = self.arena.set_idle(std::time::Duration::ZERO);
        let unbound = self.arena.flush_with_commit(&super::arena::Batch::default(), &crate::console_side::lanes_stopped, |binds, pieces| {
            self.ram().bound(binds, pieces);
        });
        self.arena.set_idle(idle);
        if let Err(result) = unbound {
            tracing::warn!(result, "arena: idle addresses could not be let go");
        }
        self.arena.let_go(range);
    }

    /// `memory`, `bytes` of the card's own, may be shown at title addresses: whoever made it fills it.
    pub(crate) fn lend(&self, memory: VkDeviceMemory, bytes: u64) {
        let place = Place { memory, start: 0, bytes };
        let mut told = self.ram();
        told.in_place.insert(memory, place);
        told.lent.insert(memory);
        drop(told);
        self.arena.pool_in_place(memory, place, false);
    }

    /// No address shows `memory` any more, and the card is done with it: it is about to be freed.
    pub(crate) fn take_back(&self, memory: VkDeviceMemory) {
        let mut told = self.ram();
        if told.lent.remove(&memory) {
            told.in_place.remove(&memory);
            drop(told);
            self.arena.pool_taken(memory);
        }
    }

    /// The pool's pages are the driver's own RAM where it gives such, so the card reads them in
    /// place; a file's otherwise, which the feed copies to the card.
    fn make_pool(&self, grain: u64, bytes: u64, card: bool, pool: &mut u64) -> VkResult {
        let sized = grain.is_power_of_two() && grain >= PAGE && bytes != 0 && aligned(bytes);
        #[cfg(windows)]
        let (takes, memory) = (super::placed::takes, Arena::placed_memory);
        #[cfg(unix)]
        let (takes, memory) = (|bytes| super::host::arena_card_pools().takes(bytes), |arena: &Arena, bytes| arena.pool_memory(bytes, true));
        if sized && card && takes(bytes) {
            match memory(&self.arena, bytes) {
                Ok((place, fd, seen)) => {
                    let made = self.ram().make_in_place(grain, bytes, place, fd, seen);
                    self.arena.pool_in_place(made, place, false);
                    *pool = made;
                    tracing::info!(pool = made, mb = bytes >> 20, "arena: a pool is card memory the CPU writes into");
                    return VK_SUCCESS;
                }
                Err(result) => tracing::warn!(result, mb = bytes >> 20, "arena: no card memory the CPU reaches; the pool is copied to the card"),
            }
        }
        if sized && super::host::arena_in_place() {
            match self.arena.pool_memory(bytes, false) {
                Ok((place, fd, seen)) => {
                    let made = self.ram().make_in_place(grain, bytes, place, fd, seen);
                    self.arena.pool_in_place(made, place, card);
                    *pool = made;
                    if std::env::var_os("PENGVIN_BIND_SIZES").is_some() {
                        tracing::info!(pool = made, kb = bytes >> 10, card, memory = format_args!("{:?}", place.memory), "arena: a pool the card reads in place");
                    }
                    return VK_SUCCESS;
                }
                Err(result) => tracing::warn!(result, mb = bytes >> 20, "arena: no RAM the card reads in place; the pool is copied"),
            }
        }
        self.make_pages(grain, bytes, card, pool)
    }

    /// `Shown` is not held while the arena imports: a submission takes it while a bind holds the
    /// arena and waits for the lanes.
    fn read_from_host(&self, pool: u64, at: u64, len: u64) -> Result<(), VkResult> {
        let end = at.checked_add(len).ok_or(VK_ERROR_FEATURE_NOT_PRESENT)?;
        let (fd, start) = {
            let ram = self.ram();
            let made = ram.pools.get(&pool).ok_or(VK_ERROR_MEMORY_MAP_FAILED)?;
            if made.bytes != len || ram.hosts.iter().any(|host| host.pool == pool || (host.at < end && at < host.end)) {
                return Err(VK_ERROR_FEATURE_NOT_PRESENT);
            }
            if ram.card.covered(at, end) {
                return Err(VK_ERROR_MEMORY_MAP_FAILED);
            }
            (made.fd.clone(), made.start)
        };
        self.arena.show_from_host(at, len, backing::raw(&fd), start)?;
        let mut ram = self.ram();
        ram.hosts.push(View {
            at,
            end,
            pool,
            delta: at.wrapping_neg(),
        });
        ram.cpu_generation += 1;
        Ok(())
    }

    /// Copies go first: they name the arena's buffer.
    ///
    /// # Safety
    ///
    /// As [`Arena::destroy`].
    pub unsafe fn destroy(&self) {
        if let Some(feed) = &self.feed {
            unsafe { feed.destroy() };
        }
        unsafe { self.arena.destroy() };
    }
}

const fn aligned(value: u64) -> bool {
    value & (PAGE - 1) == 0
}

fn inside(at: u64, len: u64, span: u64) -> bool {
    let end = at.checked_add(len);
    len != 0 && aligned(at | len) && end.is_some_and(|end| end <= span)
}

fn answer(span: u64, action: PageAction, size: u64) -> VkResult {
    match action {
        PageAction::Reserve { at } if inside(at, size, span) => VK_SUCCESS,
        PageAction::Reserve { .. } => VK_ERROR_MEMORY_MAP_FAILED,
        _ => VK_ERROR_FEATURE_NOT_PRESENT,
    }
}

impl Shown {
    fn source(&self, entry: &binds::Bind, span: u64) -> Result<Option<Source>, VkResult> {
        if !inside(entry.at, entry.len, span) {
            return Err(VK_ERROR_MEMORY_MAP_FAILED);
        }
        let binds::Source::Pages { name, offset, .. } = entry.source else {
            return Ok(None);
        };
        let (pool, limit) = match name {
            binds::Name::Pool(pool) => (pool, self.pools.get(&pool).ok_or(VK_ERROR_MEMORY_MAP_FAILED)?.bytes),
            binds::Name::Memory(memory) if self.lent.contains(&memory) => (memory, self.in_place[&memory].bytes),
            binds::Name::Memory(_) | binds::Name::Plain(_) => return Err(VK_ERROR_FEATURE_NOT_PRESENT),
        };
        if !aligned(offset) || offset.checked_add(entry.len).is_none_or(|end| end > limit) {
            return Err(VK_ERROR_MEMORY_MAP_FAILED);
        }
        Ok(Some(Source { pool, delta: offset.wrapping_sub(entry.at) }))
    }
}

/// `entries` cut where a heap shown from RAM starts or ends inside one, so each part is either
/// all over it or all off it; each with the index of the entry it is part of.
fn cut_at_hosts(hosts: &[View], entries: &[binds::Bind]) -> Vec<(usize, binds::Bind)> {
    let mut out = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let end = entry.at.saturating_add(entry.len);
        let mut cuts: Vec<u64> = hosts
            .iter()
            .flat_map(|host| [host.at, host.end])
            .filter(|&cut| entry.at < cut && cut < end)
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut from = entry.at;
        for cut in cuts.into_iter().chain([end]) {
            let skip = from - entry.at;
            let source = match entry.source {
                binds::Source::Pages { name, offset, shadow } => {
                    binds::Source::Pages { name, offset: offset.wrapping_add(skip), shadow }
                }
                binds::Source::Nothing => binds::Source::Nothing,
            };
            out.push((index, binds::Bind { at: from, len: cut - from, source }));
            from = cut;
        }
    }
    out
}

/// Whether `entry` lies over a heap shown from RAM, which binds there leave as it is; one that
/// would show anything else there, or reaches past it, is refused.
fn from_host(hosts: &[View], entry: &binds::Bind, source: Option<Source>) -> Result<bool, VkResult> {
    let (at, end) = (entry.at, entry.end());
    let Some(&host) = hosts.iter().find(|host| at < host.end && host.at < end) else {
        return Ok(false);
    };
    let own = source.is_none_or(|source| source.pool == host.pool && source.delta == host.delta);
    if own && at >= host.at && end <= host.end {
        Ok(true)
    } else {
        Err(VK_ERROR_MEMORY_MAP_FAILED)
    }
}

impl Ranges<Source> {
    fn covered(&self, at: u64, end: u64) -> bool {
        self.touching(at, end).next().is_some()
    }

    fn grant(&self, at: u64, end: u64, size: u64) -> Option<Grant> {
        let start = at / size * size;
        let stop = start + size;
        let mut parts = self.touching(start, stop);
        let (mut from, to, source) = parts.next()?;
        let offset = start.wrapping_add(source.delta);
        for (prev, end, other) in parts {
            if end != from || source != other {
                break;
            }
            from = prev;
        }
        let shared = from <= start && stop <= to && offset.is_multiple_of(size);
        Some(Grant {
            from: at,
            end,
            pool: shared.then_some(PoolPage {
                pool: source.pool,
                offset,
            }),
        })
    }

    /// A shared grant binds its whole card page to one pool page: `Err` unless all mapped in it is one source on a page.
    fn shared_grant(&self, at: u64, end: u64, size: u64) -> Option<Result<Grant, u64>> {
        let start = at / size * size;
        let mut parts = self.touching(start, start + size);
        let (_, _, source) = parts.next()?;
        let offset = start.wrapping_add(source.delta);
        let one = parts.all(|(_, _, other)| other == source) && offset.is_multiple_of(size);
        let pool = Some(PoolPage { pool: source.pool, offset });
        Some(if one { Ok(Grant { from: at, end, pool }) } else { Err(at) })
    }

    /// `Err` with the first address [`Self::shared_grant`] refuses.
    fn prepare(&self, entries: &[(u64, u64, Option<Source>)], page: u64, shared: bool) -> Result<Batch, u64> {
        let mut batch = Batch::default();
        let mut staged = Self::default();
        for &(at, end, _) in entries {
            let start = at / page * page;
            let stop = end.div_ceil(page) * page;
            for (from, to, source) in self.touching(start, stop) {
                staged.0.insert(from, (to, source));
            }
        }
        for &(at, end, source) in entries {
            let len = end - at;
            if let Some(source) = source {
                for (from, to, was) in staged.over(at, end) {
                    if was != source {
                        batch
                            .retire
                            .push((from / page..to.div_ceil(page), Renewal::Copy));
                        batch.changes.push(feed::Change::Fresh(from, to - from));
                    }
                }
                staged.insert(at, end, source);
                batch.give.push((at, len));
            } else {
                staged.remove(at, end);
                let mut gone = at / page..end.div_ceil(page);
                if staged.covered(gone.start * page, (gone.start + 1) * page) {
                    gone.start += 1;
                }
                if !gone.is_empty() && staged.covered((gone.end - 1) * page, gone.end * page) {
                    gone.end -= 1;
                }
                if !gone.is_empty() {
                    batch.retire.push((gone, Renewal::Discard));
                }
                batch.changes.push(feed::Change::Taken(at, len));
            }
        }
        for &(at, len) in &batch.give {
            for index in at / page..(at + len).div_ceil(page) {
                let (from, to) = (at.max(index * page), (at + len).min((index + 1) * page));
                let grant = if shared {
                    staged.shared_grant(from, to, page).transpose()?
                } else {
                    staged.grant(from, to, page)
                };
                batch.grants.extend(grant);
            }
        }
        Ok(batch)
    }
}

fn bind<C: Card>(
    arena: &Arena<C>,
    ram: &Mutex<Shown>,
    entries: &[binds::Bind],
    stopped: Stopped<'_>,
) -> Result<(), (usize, VkResult)> {
    let published = || ram.lock().unwrap_or_else(|e| e.into_inner());
    let (updates, asked, batch) = {
        let shown = published();
        let mut updates = Vec::with_capacity(entries.len());
        let mut asked = Vec::with_capacity(entries.len());
        for (index, entry) in cut_at_hosts(&shown.hosts, entries) {
            let source = shown.source(&entry, arena.span()).map_err(|err| (index, err))?;
            if from_host(&shown.hosts, &entry, source).map_err(|err| (index, err))? {
                continue;
            }
            updates.push((entry.at, entry.end(), source));
            asked.push(index);
        }
        let batch = shown.card.prepare(&updates, arena.page(), shown.shared).map(|mut batch| {
            if shown.shared {
                for at in batch.grants.iter().filter_map(|grant| grant.pool) {
                    if let Some(made) = shown.pools.get(&at.pool) {
                        batch.files.insert(at.pool, PoolFile { fd: Arc::clone(&made.fd), start: made.start, bytes: made.bytes });
                    }
                }
            }
            batch
        });
        (updates, asked, batch)
    };
    let batch = match batch {
        Ok(batch) => batch,
        Err(at) => {
            arena.refused(&format!("two mappings, or one off a card page, share the card page at {at:#x}"));
            return Err((asked.first().copied().unwrap_or(0), VK_ERROR_MEMORY_MAP_FAILED));
        }
    };
    let Some(first) = updates.iter().position(|entry| entry.2.is_some()).map(|first| asked[first]) else {
        arena.hide(&batch);
        published().update_card(&updates);
        for change in batch.changes {
            arena.invalidate(change);
        }
        return Ok(());
    };
    let flush = |batch: &Batch, updates: &[(u64, u64, Option<Source>)]| {
        arena.flush_with_commit(batch, stopped, |binds, pieces| {
            let mut told = published();
            told.update_card(updates);
            told.bound(binds, pieces);
        })
    };
    let mut bound = flush(&batch, &updates);
    if bound == Err(VK_ERROR_OUT_OF_HOST_MEMORY) && arena.shared() {
        // What no address shows any more may hold the RAM: unbound, it is waited for.
        let clear = Batch { clear: true, ..Batch::default() };
        bound = flush(&clear, &[]).and_then(|_| flush(&batch, &updates));
    }
    bound.map(|_| ()).map_err(|refused| (first, refused))
}

#[cfg(test)]
mod tests {
    use super::super::arena::tests::{
        LANES, PAGE as CARD_PAGE, SMALL, Stub, arena, lanes,
    };
    use super::super::arena::IDLE;
    use super::*;
    use std::cell::Cell;

    const GRAIN: u64 = 2 << 20;
    /// On Windows a section maps from multiples of 64 KiB, so each pool has its own.
    const ONE_FILE: bool = cfg!(unix);
    const FAILED: VkResult = VK_ERROR_MEMORY_MAP_FAILED;

    fn pool(ram: &mut Shown, grain: u64, bytes: u64) -> u64 {
        let mut pool = 0;
        assert_eq!(ram.make(grain, bytes, &mut pool), VK_SUCCESS);
        pool
    }

    fn described(
        ram: &Shown,
        pool: u64,
        first: u32,
        count: usize,
    ) -> Result<Vec<VkUnifiedMemoryPagePENGVIN>, VkResult> {
        let mut pages = vec![VkUnifiedMemoryPagePENGVIN::default(); count];
        match ram.pages(pool, first, &mut pages) {
            VK_SUCCESS => Ok(pages),
            refused => Err(refused),
        }
    }

    fn pages(at: u64, len: u64, pool: u64, offset: u64) -> binds::Bind {
        binds::Bind {
            at,
            len,
            source: binds::Source::Pages {
                name: binds::Name::Pool(pool),
                offset,
                shadow: binds::Shadow::Follows,
            },
        }
    }

    fn nothing(at: u64, len: u64) -> binds::Bind {
        binds::Bind { at, len, source: binds::Source::Nothing }
    }

    #[test]
    fn pools_share_one_descriptor_without_sharing_offsets() {
        let mut ram = Shown::default();
        let first = pool(&mut ram, GRAIN, 2 * GRAIN + PAGE);
        let second = pool(&mut ram, PAGE, 2 * PAGE);
        assert!(first != 0 && second != 0 && first != second);
        let page = |offset, size| VkUnifiedMemoryPagePENGVIN {
            mapOffset: offset,
            size,
            present: 1,
            bound: 0,
        };
        assert_eq!(
            described(&ram, first, 0, 3),
            Ok(vec![
                page(0, GRAIN),
                page(GRAIN, GRAIN),
                page(2 * GRAIN, PAGE)
            ])
        );
        assert_eq!(
            described(&ram, first, 2, 1),
            Ok(vec![page(2 * GRAIN, PAGE)])
        );
        assert_eq!(described(&ram, first, 3, 0), Ok(Vec::new()));
        assert_eq!(described(&ram, first, 2, 2), Err(FAILED));
        assert_eq!(described(&ram, first, 4, 0), Err(FAILED));
        assert_eq!(described(&ram, second + 1, 0, 1), Err(FAILED));
        let file = |pool: u64| backing::raw(&ram.pools[&pool].fd);
        #[cfg(unix)]
        {
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::fstat(file(first), &mut stat) }, 0);
            assert_eq!(stat.st_size as u64, 2 * GRAIN + 3 * PAGE);
        }
        assert_eq!(file(first) == file(second), ONE_FILE);
        let start = if ONE_FILE { 2 * GRAIN + PAGE } else { 0 };
        assert_eq!(
            described(&ram, second, 0, 2),
            Ok(vec![
                page(start, PAGE),
                page(start + PAGE, PAGE),
            ])
        );
    }

    #[test]
    fn arena_pool_count_can_exceed_the_process_descriptor_limit() {
        use feed::Title;

        // Also run this test with RLIMIT_NOFILE=1024, the failing NVIDIA run's soft limit.
        let mut ram = Shown::default();
        let first = pool(&mut ram, PAGE, PAGE);
        let fd = backing::raw(&ram.pools[&first].fd);
        for _ in 0..1200 {
            let id = pool(&mut ram, PAGE, PAGE);
            assert_eq!(backing::raw(&ram.pools[&id].fd) == fd, ONE_FILE);
        }

        let last = ram.made;
        assert_eq!(ram.write_pool(first, 0, &[1]), Ok(true));
        assert_eq!(ram.write_pool(last, 0, &[2]), Ok(true));
        let mut byte = [0];
        assert_eq!(ram.read(first, 0, &mut byte), Ok(true));
        assert_eq!(byte, [1]);
        assert_eq!(ram.write_pool(first, PAGE - 1, &[3, 4]), Err(FAILED));

        let mut bound = 0;
        assert_eq!(ram.free(first, &mut bound, true), VK_SUCCESS);
        assert_eq!(ram.read(first, 0, &mut byte), Ok(false));
        // Its old file range is a hole, while the neighbouring pools remain usable.
        #[cfg(unix)]
        {
            assert_eq!(
                unsafe { libc::pread(fd, byte.as_mut_ptr().cast(), byte.len(), 0) },
                1
            );
            assert_eq!(byte, [0]);
        }
        assert_eq!(ram.read(last, 0, &mut byte), Ok(true));
        assert_eq!(byte, [2]);
    }

    #[test]
    fn the_feed_finds_the_cpus_views_in_the_table_and_reads_the_pool_by_its_descriptor() {
        use feed::Title;
        use pengvin_linux::mem::{self, Access, Owner, Place};
        const K64: u64 = 0x1_0000;
        let mut ram = Shown::default();
        pool(&mut ram, PAGE, PAGE);
        let pool = pool(&mut ram, GRAIN, 2 * GRAIN);
        let pages = described(&ram, pool, 0, 2).expect("both pages");
        let from = PagesFrom {
            fd: backing::raw(&ram.pools[&pool].fd),
            card: false,
        };
        let store = mem::store(crate::um::pool_pages(from, 2 * GRAIN, GRAIN, &pages))
            .expect("the table takes the pool");
        let at = mem::reserve(
            Place::Anywhere,
            2 * K64 as usize,
            K64 as usize,
            Owner::Title,
        )
        .expect("an address");
        let offset = GRAIN + K64;
        mem::map(at, K64 as usize, store, offset, Access::ReadWrite).expect("mapped");
        let ours = |ram: &Shown| -> Vec<View> {
            let views = ram.cpu();
            views.into_iter().filter(|view| view.pool == pool).collect()
        };
        assert!(ours(&ram).is_empty(), "a store the feed was not told of");
        let before = ram.cpu_generation().unwrap();
        ram.stored(pool, store);
        let mapped = ram.cpu_generation().unwrap();
        assert_ne!(before.0, mapped.0);
        let at = at as u64;
        let view = View {
            at,
            end: at + K64,
            pool,
            delta: offset.wrapping_sub(at),
        };
        assert_eq!(ours(&ram), [view]);
        // SAFETY: the address just mapped.
        unsafe { ((at + 8) as *mut u64).write_volatile(0x7061_6765) };
        let mut bytes = [0u8; 8];
        assert_eq!(ram.read(pool, offset + 8, &mut bytes), Ok(true));
        assert_eq!(u64::from_le_bytes(bytes), 0x7061_6765);
        assert!(
            ram.read(pool, 2 * GRAIN - 4, &mut bytes).is_err(),
            "past the pool's end"
        );
        assert_eq!(ram.read(pool + 1, 0, &mut bytes), Ok(false));
        mem::unmap(at as usize, K64 as usize).expect("unmapped");
        assert_ne!(mapped.1, ram.cpu_generation().unwrap().1);
        assert!(ours(&ram).is_empty(), "an unmapped view");
        mem::close(store).expect("closed");
        mem::release(at as usize).expect("released");
        let mut bound = 0;
        assert_eq!(ram.free(pool, &mut bound, true), VK_SUCCESS);
        assert_eq!(ram.read(pool, 0, &mut bytes), Ok(false));
        assert!(ram.stores.is_empty());
    }

    struct Door {
        arena: Arena<Stub>,
        ram: Mutex<Shown>,
        stops: Cell<u32>,
        pool: u64,
    }

    const AT: u64 = 64 << 20;

    impl Door {
        fn new() -> Self {
            let (arena, _) = arena();
            let mut ram = Shown::default();
            let pool = pool(&mut ram, CARD_PAGE, 16 * CARD_PAGE);
            Self {
                arena,
                ram: Mutex::new(ram),
                stops: Cell::new(0),
                pool,
            }
        }

        fn bind(&self, entries: &[binds::Bind]) -> Result<(), (usize, VkResult)> {
            bind(&self.arena, &self.ram, entries, &lanes(&self.stops))
        }

        fn page(&self, page: u64, at: u64) -> binds::Bind {
            pages(at, CARD_PAGE, self.pool, page * CARD_PAGE)
        }

        fn show(&self, at: u64) -> Result<(), (usize, VkResult)> {
            self.bind(&[self.page(0, at)])
        }

        fn told(&self) -> Vec<(u64, u64, u64)> {
            let ram = self.ram.lock().unwrap();
            let shown = ram.card.0.iter();
            shown
                .map(|(&from, &(to, source))| (from, to, source.delta.wrapping_add(from)))
                .collect()
        }
    }

    #[test]
    fn both_copy_and_bind_release_the_titles_lock() {
        let door = Door::new();
        door.show(AT).unwrap();
        let on_stop = |send: &mut dyn FnMut(&[(VkSemaphore, u64)])| {
            assert!(door.ram.try_lock().is_ok());
            send(&LANES);
            assert!(door.ram.try_lock().is_ok());
            Ok(())
        };
        bind(&door.arena, &door.ram, &[door.page(1, AT)], &on_stop).unwrap();
        assert_eq!(door.told(), [(AT, AT + CARD_PAGE, CARD_PAGE)]);
    }

    impl feed::Copies for Stub {
        fn budget(&self) -> usize {
            self.sent().budget
        }

        fn send(
            &mut self,
            staged: &[u8],
            regions: &[feed::Region],
            zeros: &[(u64, u64)],
            _: &[(VkSemaphore, u64)],
            _: u64,
        ) -> Result<feed::SendResult, VkResult> {
            if let Some(room) = &mut self.sent().room {
                if *room == 0 {
                    return Ok(feed::SendResult::Wait(0xfeed, 1));
                }
                *room -= 1;
            }
            for &(at, len) in zeros {
                self.write(at, &vec![0; len as usize]);
            }
            for r in regions {
                self.write(r.at, &staged[r.from as usize..(r.from + r.len) as usize]);
            }
            let mut card = self.sent();
            card.uploads.extend(regions.iter().map(|r| (r.at, r.len)));
            card.uploads.extend_from_slice(zeros);
            Ok(feed::SendResult::Ok)
        }
    }

    type Memory<W = Unwatched> = ArenaMemory<Stub, Stub, W>;

    fn device<W: feed::Watch>(budget: usize, watch: W) -> (Memory<W>, Stub) {
        let (arena, card) = arena();
        card.sent().budget = budget;
        (ArenaMemory::new(arena, Feed::new(card.clone(), watch, 0xfeed)), card)
    }

    struct Unwatched;
    impl feed::Watch for Unwatched {
        fn written(&mut self, _: &mut feed::WatchRun) -> feed::Written {
            feed::Written::All
        }
    }

    fn fill_pool<C: Card, U: feed::Copies, W: feed::Watch>(
        memory: &ArenaMemory<C, U, W>,
        pool: u64,
        byte: u8,
        len: u64,
    ) {
        let bytes = vec![byte; len as usize];
        assert_eq!(
            feed::Title::write_pool(&*memory.ram(), pool, 0, &bytes),
            Ok(true)
        );
    }

    fn uploading(bytes: [u8; 2]) -> (Memory, Stub, [u64; 2]) {
        let (memory, card) = device(CARD_PAGE as usize, Unwatched);
        let pools = bytes.map(|byte| {
            let id = pool(&mut memory.ram(), PAGE, CARD_PAGE);
            fill_pool(&memory, id, byte, CARD_PAGE);
            id
        });
        (memory, card, pools)
    }

    #[test]
    fn replacing_or_remapping_one_view_keeps_the_shared_piece_and_neighbours_gpu_writes() {
        for mode in 0..3 {
            let (memory, card, [one, two]) = uploading([17, 19]);
            let stops = Cell::new(0);
            let bind = |entries: &[binds::Bind]| {
                super::bind(&memory.arena, &memory.ram, entries, &lanes(&stops)).unwrap()
            };
            bind(&[pages(AT, CARD_PAGE, one, 0)]);
            memory.card_waits(&|| Ok(Vec::new())).unwrap();
            card.write(AT + PAGE, &[219; PAGE as usize]);
            card.write(AT, &[220; PAGE as usize]);
            if mode != 0 {
                bind(&[nothing(AT, PAGE)]);
            }
            let new_pool = if mode == 2 { one } else { two };
            bind(&[pages(AT, PAGE, new_pool, 0)]);
            memory.card_waits(&|| Ok(Vec::new())).unwrap();
            assert_eq!(
                card.read(AT, PAGE),
                vec![if mode == 2 { 17 } else { 19 }; PAGE as usize].as_slice()
            );
            assert_eq!(
                card.read(AT + PAGE, PAGE),
                vec![219; PAGE as usize].as_slice()
            );
            let sent = card.sent();
            let card_saw = (sent.copies.len(), sent.binds.len(), stops.get());
            let replaced = if mode == 0 { (1, 2, 1) } else { (0, 1, 0) };
            assert_eq!(card_saw, replaced, "mode {mode}");
        }
    }

    type CardMemory = ArenaMemory<super::super::arena::VkCard, feed::VkCopies, Unwatched>;

    fn on_the_card_memory() -> (&'static crate::vk::VkContext, CardMemory, u64) {
        let (ctx, arena, page) = super::super::arena::tests::on_the_card(SMALL, IDLE);
        assert!(page >= 2 * PAGE, "no shared arena page: {page} bytes");
        let (copies, clock) = feed::VkCopies::new(feed::On {
            device: ctx.device,
            dev: &ctx.dev,
            queue: ctx.transfer_queue().clone(),
            memory: &ctx.memory_properties,
            arena: super::super::arena::Pieces::whole(arena.buffer()),
            origin: arena.origin(),
        })
        .unwrap();
        let memory = ArenaMemory::new(arena, Feed::new(copies, Unwatched, clock));
        (ctx, memory, page)
    }

    #[test]
    fn on_the_card_replacing_one_view_feeds_it_and_keeps_a_neighbours_gpu_writes() {
        use super::super::arena::tests::{
            DESTINATION, copy, finish, for_the_cpu, host_buffer, no_lanes, read, send,
        };
        let (ctx, memory, page) = on_the_card_memory();
        let one = pool(&mut memory.ram(), PAGE, page);
        let two = pool(&mut memory.ram(), PAGE, page);
        fill_pool(&memory, one, 17, page);
        fill_pool(&memory, two, 19, page);
        bind(
            &memory.arena,
            &memory.ram,
            &[pages(AT, page, one, 0)],
            &no_lanes,
        )
        .unwrap();
        let CardWaits::Ready(waits) = memory.card_waits(&|| Ok(Vec::new())).unwrap() else {
            panic!("ring unexpectedly full");
        };
        let bytes = vec![219u8; PAGE as usize];
        let wrote = send(ctx, ctx.graphics_queue(), &waits, &[], |cmd| unsafe {
            (ctx.dev.cmd_update_buffer)(
                cmd,
                memory.arena.buffer(),
                AT + PAGE,
                PAGE,
                bytes.as_ptr().cast(),
            );
        });
        finish(wrote);
        bind(
            &memory.arena,
            &memory.ram,
            &[pages(AT, PAGE, two, 0)],
            &no_lanes,
        )
        .unwrap();
        assert_eq!(memory.arena.wait(), Some((memory.arena.clock(), 3)));
        assert_eq!(memory.arena.counts().2, 1);
        let CardWaits::Ready(waits) = memory.card_waits(&|| Ok(Vec::new())).unwrap() else {
            panic!("ring unexpectedly full");
        };
        let back = host_buffer(ctx, 2 * PAGE, DESTINATION);
        let readback = send(ctx, ctx.graphics_queue(), &waits, &[], |cmd| {
            copy(
                ctx,
                cmd,
                (memory.arena.buffer(), AT),
                (back.buffer, 0),
                2 * PAGE,
            );
            for_the_cpu(ctx, cmd);
        });
        finish(readback);
        assert_eq!(
            &read(&back, 2 * PAGE)[..PAGE as usize],
            vec![19; PAGE as usize].as_slice()
        );
        assert_eq!(&read(&back, 2 * PAGE)[PAGE as usize..], bytes.as_slice());
        unsafe {
            memory.feed.as_ref().unwrap().destroy();
            memory.arena.destroy();
        }
    }

    #[test]
    fn on_the_card_bytes_written_through_one_alias_are_read_through_another() {
        one_alias_is_read_through_another(on_the_card_memory());
    }

    fn one_alias_is_read_through_another((ctx, memory, page): (&'static crate::vk::VkContext, CardMemory, u64)) {
        use super::super::arena::tests::{
            DESTINATION, copy, finish, for_a_copy, for_the_cpu, host_buffer, no_lanes, read, send,
        };
        let p = pool(&mut memory.ram(), PAGE, page);
        let initial = vec![0x11u8; page as usize];
        let seen = backing::Mapped::of(&memory.ram().pools[&p].fd, 0, page).expect("the pool's file is mapped");
        // SAFETY: `initial` is `initial.len()` live bytes, and `seen` maps as many.
        unsafe { std::ptr::copy_nonoverlapping(initial.as_ptr(), seen.at as *mut u8, initial.len()) };

        let a = AT;
        let b = AT + 4 * page;
        bind(&memory.arena, &memory.ram, &[pages(a, page, p, 0)], &no_lanes).unwrap();
        let CardWaits::Ready(waits) = memory.card_waits(&|| Ok(Vec::new())).unwrap() else {
            panic!("ring unexpectedly full");
        };
        assert_eq!(memory.arena.pieces(), 1);

        let from_a = vec![0xABu8; PAGE as usize];
        let wrote_a = send(ctx, ctx.graphics_queue(), &waits, &[], |cmd| {
            // SAFETY: `cmd` is recording, the update copies `from_a` while it is live, and
            // `[a + PAGE, a + 2 * PAGE)` is inside the `page` bound at `a`, as `page >= 2 * PAGE`.
            unsafe {
                (ctx.dev.cmd_update_buffer)(
                    cmd,
                    memory.arena.buffer(),
                    a + PAGE,
                    PAGE,
                    from_a.as_ptr().cast(),
                );
            }
        });
        // A fence wait orders the host, not later device reads: each readback on this queue
        // starts with a transfer-write to transfer-read barrier over what was submitted before.
        finish(wrote_a);

        let fed = || memory.feed.as_ref().map(|feed| feed.counts().2.bytes);
        let bytes_before = fed();
        bind(&memory.arena, &memory.ram, &[pages(b, page, p, 0)], &no_lanes).unwrap();
        assert_eq!(memory.arena.pieces(), 1, "both aliases share one card piece");
        assert_eq!(memory.arena.counts().0, 2, "two addresses bound");
        let CardWaits::Ready(waits) = memory.card_waits(&|| Ok(Vec::new())).unwrap() else {
            panic!("ring unexpectedly full");
        };
        assert_eq!(fed(), bytes_before, "joining a live alias sends nothing whole");

        let back = host_buffer(ctx, 2 * PAGE, DESTINATION);
        let read_b = send(ctx, ctx.graphics_queue(), &waits, &[], |cmd| {
            for_a_copy(ctx, cmd);
            copy(
                ctx,
                cmd,
                (memory.arena.buffer(), b),
                (back.buffer, 0),
                2 * PAGE,
            );
            for_the_cpu(ctx, cmd);
        });
        finish(read_b);
        assert_eq!(&read(&back, 2 * PAGE)[..PAGE as usize], &initial[..PAGE as usize]);
        assert_eq!(&read(&back, 2 * PAGE)[PAGE as usize..], from_a.as_slice());

        let from_b = vec![0xCDu8; PAGE as usize];
        let wrote_b = send(ctx, ctx.graphics_queue(), &[], &[], |cmd| {
            // SAFETY: `cmd` is recording, the update copies `from_b` while it is live, and
            // `[b, b + PAGE)` is inside the `page` bound at `b`.
            unsafe {
                (ctx.dev.cmd_update_buffer)(
                    cmd,
                    memory.arena.buffer(),
                    b,
                    PAGE,
                    from_b.as_ptr().cast(),
                );
            }
        });
        finish(wrote_b);
        let read_a = send(ctx, ctx.graphics_queue(), &[], &[], |cmd| {
            for_a_copy(ctx, cmd);
            copy(
                ctx,
                cmd,
                (memory.arena.buffer(), a),
                (back.buffer, 0),
                2 * PAGE,
            );
            for_the_cpu(ctx, cmd);
        });
        finish(read_a);
        assert_eq!(&read(&back, 2 * PAGE)[..PAGE as usize], from_b.as_slice());
        assert_eq!(&read(&back, 2 * PAGE)[PAGE as usize..], from_a.as_slice());

        // SAFETY: every submission naming the arena's buffer has finished, `memory` is not used
        // again, and the feed's copies, which name that buffer, go first.
        unsafe {
            memory.feed.iter().for_each(|feed| feed.destroy());
            memory.arena.destroy();
        }
    }

    #[test]
    fn shown_sparse_run_skips_memfd_holes_and_bounds_written_data_runs() {
        // A section does not tell what of it was never written: on Windows all of a pool is data.
        let run = |unwritten: bool, to: u64, asked: u64| Some(if cfg!(windows) { (false, asked) } else { (unwritten, to) });
        let mut ram = Shown::default();
        let mut pool = 0;
        assert_eq!(ram.make(PAGE, 10 * PAGE, &mut pool), VK_SUCCESS);
        {
            let told = &ram;
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 0, 10 * PAGE),
                run(true, 10 * PAGE, 10 * PAGE)
            );
            assert_eq!(
                feed::Title::write_pool(&*told, pool, 5 * PAGE + 12, &[0xAB, 0xCD]),
                Ok(true)
            );
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 0, 10 * PAGE),
                run(true, 5 * PAGE, 10 * PAGE)
            );
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 5 * PAGE, 10 * PAGE),
                run(false, 6 * PAGE, 10 * PAGE)
            );
            // Sub-page end must not panic in clamp.
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 5 * PAGE, 5 * PAGE + 100),
                Some((false, 5 * PAGE + 100))
            );
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 6 * PAGE, 10 * PAGE),
                run(true, 10 * PAGE, 10 * PAGE)
            );
            assert_eq!(feed::Title::sparse_run(&*told, pool + 99, 0, PAGE), None);
        }
    }
}
