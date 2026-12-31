//! Card memory the CPU writes straight into, on Windows: mapped by the card's driver at the title's
//! own address, as [`pengvin_linux::mem::Placed`] has it. A driver maps an allocation at one address
//! at a time, so it is for pools the title is shown once and whole ([`asked`]); the others are RAM the
//! feed copies to the card.
//!
//! AMD's driver (26.12.1, `notes/win/cardmap.py` and `cardkeep.py`) chooses the address when the memory is made, so it
//! is made with the title's address the only one free. It keeps it mapped there until it is freed, and
//! three seconds more under 256 MiB: such memory is kept and shown again there ([`super::arena`]).
//!
//! From Darner (`darner-gpu/src/rebar_pool.rs`), which does it with D3D12's upload heaps.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use super::ffi::*;

/// Mappings refused in a row before none is tried for a moment.
const REFUSED_AT_MOST: u32 = 3;
static REFUSED: AtomicU32 = AtomicU32::new(0);
static LAST_REFUSED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
const REST: std::time::Duration = std::time::Duration::from_millis(500);

thread_local! {
    static WHOLE: Cell<Option<usize>> = const { Cell::new(None) };
    static SMALL: Cell<bool> = const { Cell::new(false) };
    static LANDED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `make`, whose pool may be smaller than [`super::host::WHOLE_LEAST`]; whether it became such memory.
#[cfg(windows)]
pub(crate) fn small<R>(make: impl FnOnce() -> R) -> (R, bool) {
    LANDED.set(false);
    let before = SMALL.replace(true);
    let made = make();
    SMALL.set(before);
    (made, LANDED.get())
}

/// Runs `make`, which makes a pool that is shown once, whole, at `at`.
pub(crate) fn asked<R>(at: usize, make: impl FnOnce() -> R) -> R {
    let before = WHOLE.replace(Some(at));
    let made = make();
    WHOLE.set(before);
    made
}

/// Where the title is to be shown the pool being made.
pub(super) fn wanted() -> Option<usize> {
    WHOLE.get()
}

/// AMD's driver rounds an allocation up to whole MiB and wants that much address space: it refuses one of
/// 94.56 MiB where only so much is free (`notes/win/cardsize.py`).
const WHOLE_UNIT: u64 = 1 << 20;

/// Refusals come together while the PC is short of memory, and pass: after some in a row none is asked for until
/// [`REST`] is over. Given up for good, every later pool lay in RAM and on the card as well.
fn resting() -> bool {
    REFUSED.load(Ordering::Relaxed) >= REFUSED_AT_MOST
        && LAST_REFUSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some_and(|at| at.elapsed() < REST)
}

fn refused() {
    *LAST_REFUSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::time::Instant::now());
    REFUSED.fetch_add(1, Ordering::Relaxed);
}

/// Whether the pool of `bytes` being made may be such memory.
pub(crate) fn takes(bytes: u64) -> bool {
    WHOLE.get().is_some()
        && bytes.is_multiple_of(WHOLE_UNIT) && !resting() && super::host::arena_card_pools().takes(if SMALL.get() { bytes.max(super::host::WHOLE_LEAST) } else { bytes })
}

/// What makes such memory: plain allocations of `kind`, which the driver maps.
#[derive(Clone, Copy)]
pub(super) struct Maker {
    pub device: VkDevice,
    pub kind: u32,
    pub allocate: PFN_vkAllocateMemory,
    pub free: PFN_vkFreeMemory,
    pub map: PFN_vkMapMemory,
}

impl Maker {
    /// `bytes` of card memory mapped at `at`, where the title's reservation has nothing.
    pub fn make(&self, at: usize, bytes: u64) -> Result<Memory, VkResult> {
        let len = usize::try_from(bytes).map_err(|_| VK_ERROR_OUT_OF_HOST_MEMORY)?;
        let mut failed = VK_ERROR_MEMORY_MAP_FAILED;
        let (made, elsewhere) = pengvin_linux::mem::make_placed(at, len, || {
            let flags = VkMemoryAllocateFlagsInfo {
                sType: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
                pNext: std::ptr::null(),
                flags: VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT,
                deviceMask: 0,
            };
            let info = VkMemoryAllocateInfo {
                sType: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                pNext: (&raw const flags).cast(),
                allocationSize: bytes,
                memoryTypeIndex: self.kind,
            };
            let (mut memory, mut landed) = (VK_NULL_HANDLE, std::ptr::null_mut());
            crate::footprint::site(crate::footprint::Site::UmPool);
            // SAFETY: a plain allocation.
            let result = unsafe { (self.allocate)(self.device, &info, std::ptr::null(), &mut memory) };
            if result != VK_SUCCESS {
                failed = result;
                return None;
            }
            // SAFETY: live memory the CPU can reach, not mapped yet; it stays mapped until it is freed.
            let result = unsafe { (self.map)(self.device, memory, 0, VK_WHOLE_SIZE, 0, &mut landed) };
            // Memory that would not map counts as landed elsewhere, so that it is freed.
            Some((if result == VK_SUCCESS { landed as usize } else { 0 }, memory))
        });
        for memory in elsewhere {
            // SAFETY: made just now and never used; freeing unmaps it.
            unsafe { (self.free)(self.device, memory, std::ptr::null()) };
        }
        match made {
            Ok(memory) => {
                LANDED.set(true);
                REFUSED.store(0, Ordering::Relaxed);
                Ok(Memory::new(memory, at, len))
            }
            Err(why) => {
                refused();
                tracing::warn!(at = format_args!("{at:#x}"), mb = bytes >> 20, %why, failed, "no card memory at the title's address");
                Err(failed)
            }
        }
    }
}

pub(crate) struct Memory {
    pub memory: VkDeviceMemory,
    pub bytes: usize,
    home: usize,
    at: AtomicUsize,
}

impl std::fmt::Debug for Memory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "card memory {:#x} at {:#x}+{:#x}", self.memory, self.home, self.bytes)
    }
}

impl Memory {
    pub fn new(memory: VkDeviceMemory, home: usize, bytes: usize) -> Self {
        Self { memory, bytes, home, at: AtomicUsize::new(0) }
    }

    /// Where the title is shown it, if it is.
    pub fn at(&self) -> Option<usize> {
        Some(self.at.load(Ordering::Acquire)).filter(|&at| at != 0)
    }
}

impl pengvin_linux::mem::Placed for Memory {
    fn bytes(&self) -> usize {
        self.bytes
    }

    fn home(&self) -> usize {
        self.home
    }

    fn landed(&self) {
        // SAFETY: the whole mapping, which nobody has been shown yet. No driver promises it zeroed.
        unsafe { std::ptr::write_bytes(self.home as *mut u8, 0, self.bytes) };
        self.at.store(self.home, Ordering::Release);
    }

    fn hidden(&self) {
        self.at.store(0, Ordering::Release);
    }
}

/// Where this driver puts the CPU's view of card memory, a line each, for the driver check: whether it
/// chooses when the memory is made or when it is mapped, and whether it then takes the only hole left.
pub fn probe(ctx: &super::VkContext, at: usize) -> Vec<String> {
    const LEN: usize = 64 << 20;
    let wanted = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT | VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT;
    let types = &ctx.memory_properties;
    let Some(kind) = (0..types.memoryTypeCount).find(|&i| types.memoryTypes[i as usize].propertyFlags & wanted == wanted) else {
        return vec!["no card memory the CPU can reach".into()];
    };
    let make = || {
        let info = VkMemoryAllocateInfo {
            sType: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            pNext: std::ptr::null(),
            allocationSize: LEN as u64,
            memoryTypeIndex: kind,
        };
        let mut memory = VK_NULL_HANDLE;
        // SAFETY: a plain allocation.
        let result = unsafe { (ctx.dev.allocate_memory)(ctx.device, &info, std::ptr::null(), &mut memory) };
        (result == VK_SUCCESS).then_some(memory)
    };
    let map = |memory| {
        let mut at = std::ptr::null_mut();
        // SAFETY: live memory the CPU can reach, not mapped.
        let result = unsafe { (ctx.dev.map_memory)(ctx.device, memory, 0, VK_WHOLE_SIZE, 0, &mut at) };
        (result == VK_SUCCESS).then_some(at as usize)
    };
    // SAFETY: mapped by `map`, and nobody uses it.
    let unmap = |memory| unsafe { (ctx.dev.unmap_memory)(ctx.device, memory) };
    // SAFETY: made by `make`, not mapped, never used by the card.
    let free = |memory| unsafe { (ctx.dev.free_memory)(ctx.device, memory, std::ptr::null()) };
    let mut told = Vec::new();

    if let Some(memory) = make() {
        let first = map(memory);
        unmap(memory);
        let empty = first.is_some_and(pengvin_linux::mem::is_free);
        let (second, _) = pengvin_linux::mem::steered(at, LEN, || map(memory));
        unmap(memory);
        told.push(format!("made and mapped freely: {first:x?}, free after unmapping: {empty}; mapped again with one hole at {at:#x}: {second:x?}"));
        free(memory);
    }
    let ((memory, seen), hole) = pengvin_linux::mem::steered(at, LEN, || {
        let memory = make();
        (memory, memory.and_then(map))
    });
    told.push(format!("made and mapped with one hole at {at:#x} (had: {hole}): {seen:x?}, there: {}", seen == Some(at)));
    if let Some(memory) = memory {
        if seen.is_some() {
            unmap(memory);
        }
        free(memory);
    }
    told
}
