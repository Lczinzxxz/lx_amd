//! Title heaps the card reads from the CPU's own large pages, through Linux's udmabuf.
use std::ffi::CStr;
use std::fs::OpenOptions;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Instant;

use pengvin_linux::{mem, sys};

use super::{GRAIN, Um, binds, stores};
use crate::vk::ffi::*;

#[repr(C)]
struct Create {
    memfd: u32,
    flags: u32,
    offset: u64,
    size: u64,
}

static UDMABUF_UNAVAILABLE: AtomicBool = AtomicBool::new(false);

struct TempMap {
    base: *mut libc::c_void,
    len: usize,
}

impl Drop for TempMap {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.base, self.len) };
    }
}

fn populate_large_memfd(fd: i32, total: usize, collapse: bool) -> Option<(mem::Large, u128)> {
    let grain = GRAIN as usize;
    let span = total.checked_add(grain)?;
    let res = unsafe {
        libc::mmap(
            ptr::null_mut(),
            span,
            libc::PROT_NONE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if res == libc::MAP_FAILED {
        return None;
    }
    let _guard = TempMap { base: res, len: span };
    let aligned = (res as usize).next_multiple_of(grain);
    let got = unsafe {
        libc::mmap(
            aligned as *mut libc::c_void,
            total,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED | libc::MAP_FIXED,
            fd,
            0,
        )
    };
    if got != aligned as *mut libc::c_void {
        return None;
    }
    let began = Instant::now();
    if unsafe { libc::madvise(got, total, libc::MADV_HUGEPAGE) } != 0 {
        return None;
    }
    let large = populate(aligned..aligned + total, collapse)?;
    Some((large, began.elapsed().as_millis()))
}

const FILLERS: usize = 4;
const TURN: usize = 32 << 20;

fn populate(pages: std::ops::Range<usize>, collapse: bool) -> Option<mem::Large> {
    let turns: Vec<usize> = pages.clone().step_by(TURN).collect();
    let next = AtomicUsize::new(0);
    let fills = || {
        let mut large = mem::Large::default();
        while let Some(&at) = turns.get(next.fetch_add(1, Ordering::Relaxed)) {
            let end = pages.end.min(at + TURN);
            if unsafe { libc::madvise(at as *mut libc::c_void, end - at, libc::MADV_POPULATE_WRITE) } != 0 {
                return None;
            }
            if collapse {
                let own = mem::make_large(at..end);
                large.made += own.made;
                large.refused += own.refused;
            }
        }
        Some(large)
    };
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..FILLERS.min(turns.len()))
            .filter_map(|_| {
                std::thread::Builder::new()
                    .name("title heap".into())
                    .spawn_scoped(scope, || {
                        let _ = pengvin_linux::cpu::unpin_current();
                        fills()
                    })
                    .ok()
            })
            .collect();
        others.into_iter().fold(fills(), |sum, other| {
            let (sum, own) = (sum?, other.join().ok().flatten()?);
            Some(mem::Large { made: sum.made + own.made, refused: sum.refused + own.refused })
        })
    })
}

fn sealed(label: &'static CStr, bytes: u64) -> Option<OwnedFd> {
    let file = sys::memfd(label, libc::MFD_ALLOW_SEALING | libc::MFD_CLOEXEC, bytes as usize).ok()?;
    (unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_SHRINK) } == 0).then_some(file.into())
}

const HEAP: &CStr = c"title heap";
const HEAP_ROOM: usize = 4 << 30;

type Gathered = Option<(OwnedFd, mem::Large, u128)>;

static GATHERED: Mutex<Vec<(u64, JoinHandle<Gathered>)>> = Mutex::new(Vec::new());

fn gathering() -> MutexGuard<'static, Vec<(u64, JoinHandle<Gathered>)>> {
    GATHERED.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn gather_ahead(sizes: &[u64]) {
    let shares = || {
        let ctx = crate::vk::VkContext::global().ok()?;
        (ctx.extensions.dma_buf && ctx.host().provider.shows_device_memory).then_some(())?;
        OpenOptions::new().read(true).write(true).open("/dev/udmabuf").ok()
    };
    if mem::available() < sizes.iter().sum::<u64>() as usize + HEAP_ROOM || shares().is_none() {
        return;
    }
    for &bytes in sizes {
        let spawned = pengvin_linux::thread::spawn(pengvin_linux::thread::Class::Io, "title heap", 0, move || {
            let file = sealed(HEAP, bytes)?;
            let (large, ms) = populate_large_memfd(file.as_raw_fd(), bytes as usize, true)?;
            Some((file, large, ms))
        });
        match spawned {
            Ok(thread) => gathering().push((bytes, thread)),
            Err(error) => tracing::debug!(%error, bytes, "title heap: not gathered ahead"),
        }
    }
}

pub fn drop_gathered() {
    let unasked = std::mem::take(&mut *gathering());
    if !unasked.is_empty() {
        tracing::info!(heaps = unasked.len(), "title heap: gathered for nothing, given back");
    }
}

fn gathered(bytes: u64) -> Gathered {
    let own = {
        let mut own = gathering();
        let nth = own.iter().position(|(size, _)| *size == bytes)?;
        own.swap_remove(nth).1
    };
    own.join().ok().flatten()
}

impl Um {
    fn make_dense_backing(
        &self,
        bytes: u64,
        phase: u64,
        headroom: usize,
        label: &'static CStr,
        collapse: bool,
    ) -> Option<(binds::Name, usize, mem::Store, mem::Large, u128)> {
        let phase = phase & (GRAIN - 1);
        if !self.ctx.extensions.dma_buf
            || !bytes.is_multiple_of(GRAIN)
            || !phase.is_multiple_of(mem::PAGE as u64)
        {
            return None;
        }
        let total = phase.checked_add(bytes)?.next_multiple_of(GRAIN);
        let ahead = (phase == 0 && label == HEAP).then(|| gathered(total)).flatten();
        if ahead.is_none() && mem::available() < total as usize + headroom {
            return None;
        }
        let ram = self.ram?;
        let query: PFN_vkGetMemoryFdPropertiesKHR = unsafe {
            load_device_fn(self.ctx.inst.get_device_proc_addr, self.ctx.device, c"vkGetMemoryFdPropertiesKHR")?
        };
        let device = match OpenOptions::new().read(true).write(true).open("/dev/udmabuf") {
            Ok(device) => device,
            Err(_) => {
                UDMABUF_UNAVAILABLE.store(true, Ordering::Relaxed);
                return None;
            }
        };
        let (file, ahead) = match ahead {
            Some((file, large, ms)) => (file, Some((large, ms))),
            None => (sealed(label, total)?, None),
        };
        // When `phase != 0`, populate and collapse the 2 MiB shmem folios at file offset 0 before
        // mapping the `window` at `phase`: Linux only installs 2 MiB PMDs when VA and file offset
        // share the same 2 MiB phase (`(va & 0x1fffff) == (off & 0x1fffff)`).
        let pre_populated = if phase != 0 {
            Some(populate_large_memfd(file.as_raw_fd(), total as usize, collapse)?)
        } else {
            None
        };
        let create = Create { memfd: file.as_raw_fd() as u32, flags: 1, offset: phase, size: bytes };
        let store = mem::store(mem::Pages {
            kind: mem::Kind::Ram,
            fd: file.into_raw_fd(),
            ours: true,
            bytes: bytes as usize,
            grain: bytes.next_power_of_two() as usize,
            offsets: vec![Some(phase)],
            whole: false,
            window: true,
            homed: false,
        })
        .ok()?;
        let made = mem::window(store).and_then(|cpu| {
            let (large, ms) = if let Some(done) = pre_populated {
                done
            } else {
                let at = cpu as *mut libc::c_void;
                let began = Instant::now();
                if unsafe { libc::madvise(at, bytes as usize, libc::MADV_HUGEPAGE) } != 0 {
                    return None;
                }
                // Boot heaps use `MADV_COLLAPSE`; named pools rely on `MADV_HUGEPAGE` +
                // `MADV_POPULATE_WRITE` so 2 MiB shmem folios are populated directly under
                // `shmem_enabled=advise` without forcing synchronous compaction.
                let own = populate(cpu..cpu + bytes as usize, collapse && ahead.is_none())?;
                ahead.unwrap_or((own, began.elapsed().as_millis()))
            };
            let fd = unsafe { libc::ioctl(device.as_raw_fd(), 0x4018_7542, &raw const create) };
            if fd < 0 {
                return None;
            }
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let mut props = VkMemoryFdPropertiesKHR {
                sType: VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR,
                pNext: ptr::null_mut(),
                memoryTypeBits: 0,
            };
            let handle = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;
            let result = unsafe { query(self.ctx.device, handle, fd.as_raw_fd(), &mut props) };
            if result != VK_SUCCESS || props.memoryTypeBits & (1 << ram) == 0 {
                tracing::debug!(result, ram, types = props.memoryTypeBits, "title heap: the card did not offer cached RAM for this buffer");
                return None;
            }
            let import = VkImportMemoryFdInfoKHR {
                sType: VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR,
                pNext: ptr::null(),
                handleType: handle,
                fd: fd.as_raw_fd(),
            };
            let info = VkMemoryAllocateInfo {
                sType: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                pNext: (&raw const import).cast(),
                allocationSize: bytes,
                memoryTypeIndex: ram,
            };
            let mut memory = VK_NULL_HANDLE;
            crate::footprint::site(crate::footprint::Site::UmPool);
            if unsafe { (self.ctx.dev.allocate_memory)(self.ctx.device, &info, ptr::null(), &mut memory) } != VK_SUCCESS {
                return None;
            }
            let _ = fd.into_raw_fd();
            Some((binds::Name::Memory(memory), cpu, large, ms))
        });
        if let Some((name, cpu, large, ms)) = made {
            Some((name, cpu, store, large, ms))
        } else {
            let _ = mem::close(store);
            None
        }
    }

    pub(super) fn dense_heap(&self, bytes: u64) -> Option<(binds::Name, usize)> {
        if !(256 << 20..=2 << 30).contains(&bytes) {
            return None;
        }
        let (name, cpu, store, mem::Large { made, refused }, ms) =
            self.make_dense_backing(bytes, 0, HEAP_ROOM, HEAP, true)?;
        tracing::info!(made, refused, ms, "title heap: gathered into large pages");
        stores().insert(name, store);
        tracing::info!(mib = bytes >> 20, "title heap: the card shares the CPU's large-page backing");
        Some((name, cpu))
    }

    pub(super) fn dense_named_pool(&self, bytes: u64, phase: u64) -> Option<(binds::Name, usize)> {
        if UDMABUF_UNAVAILABLE.load(Ordering::Relaxed)
            || !(32 << 20..=2 << 30).contains(&bytes)
        {
            return None;
        }
        let (name, cpu, store, _, ms) =
            self.make_dense_backing(bytes, phase, 4 << 30, c"title dense pool", false)?;
        stores().insert(name, store);
        tracing::info!(
            mib = bytes >> 20,
            phase_kib = (phase & (GRAIN - 1)) >> 10,
            ms,
            "title dense pool: backed with 2 MiB huge-page udmabuf"
        );
        Some((name, cpu))
    }
}
