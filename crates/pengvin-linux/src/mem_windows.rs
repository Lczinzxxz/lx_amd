//! Windows virtual memory, placeholder reservations, section views, and hybrid dirty-page tracking.
//!
//! - Pure anonymous reservations use `VirtualAlloc2(MEM_RESERVE | MEM_WRITE_WATCH)` when possible
//!   so dirty-page draining reads kernel PTE dirty bits via `GetWriteWatch` with **zero page faults**.
//! - Reservations supporting shared `Store` views (`GRAIN = 2 MiB`) use `VirtualAlloc2(MEM_RESERVE |
//!   MEM_RESERVE_PLACEHOLDER)` + `MapViewOfFile3(MEM_REPLACE_PLACEHOLDER)` + `UnmapViewOfFile2`,
//!   tracked by a lock-free `PAGE_READONLY` + VEH `Order::Dirty` atomic dirty bitmap.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fmt;
use std::io;
use std::ops::Range;
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use pengvin_probe::{Mutex, MutexGuard};

use crate::winapi;

pub const PAGE: usize = 4096;
pub const ALLOC_GRANULARITY: usize = 64 << 10;
pub const SPACE: Range<usize> = (4 << 20)..(1 << 37);
/// Where memory for the card begins when the card has the title's own addresses: Windows keeps parts of the card's
/// addresses below 1.75 GiB for itself (measured: 64 KiB to 64 MiB, and 256 MiB to 1.75 GiB).
pub const CARD_START: usize = 2 << 30;
/// Card addresses AMD's Direct3D 12 driver, which shows our windows, insists on [measured, 32.0.x]: it does not start when
/// they are taken. No title memory lies there.
const CARD_HOLES: [Range<usize>; 2] = [(4 << 30)..(4 << 30) + HOLE, (8 << 30)..(8 << 30) + HOLE];
/// Overlays draw with that driver too. With 16 MiB the device was lost at the first picture RivaTuner drew on, and in the
/// same way by a table of a million descriptors (32 MiB) of our own; with 128 MiB neither [measured 28 Dec]. The same
/// number is in radv_wddm2_reserve_title and radv_wddm2_wsi_get_d3d12_device_locked.
const HOLE: usize = 128 << 20;

pub use crate::sys::page_size;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Access {
    None,
    Read,
    ReadWrite,
    ReadExecute,
    ReadWriteExecute,
}

impl Access {
    pub fn bits(self) -> u32 {
        match self {
            Access::None => winapi::PAGE_NOACCESS,
            Access::Read => winapi::PAGE_READONLY,
            Access::ReadWrite => winapi::PAGE_READWRITE,
            Access::ReadExecute => winapi::PAGE_EXECUTE_READ,
            Access::ReadWriteExecute => winapi::PAGE_EXECUTE_READWRITE,
        }
    }

    fn from_win(prot: u32) -> Access {
        match prot & 0xFF {
            winapi::PAGE_EXECUTE_READWRITE | winapi::PAGE_EXECUTE_WRITECOPY => {
                Access::ReadWriteExecute
            }
            winapi::PAGE_EXECUTE_READ | winapi::PAGE_EXECUTE => Access::ReadExecute,
            winapi::PAGE_READWRITE | winapi::PAGE_WRITECOPY => Access::ReadWrite,
            winapi::PAGE_READONLY => Access::Read,
            _ => Access::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Reserved,
    Committed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Nothing,
    Anonymous,
    Store { store: Store, offset: u64 },
}

impl Source {
    /// What is seen `by` bytes further on.
    fn skip(self, by: usize) -> Source {
        match self {
            Source::Store { store, offset } => Source::Store { store, offset: offset + by as u64 },
            other => other,
        }
    }

    pub fn shown(self) -> bool {
        matches!(self, Source::Store { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Title,
    Image,
    Ours,
}

#[derive(Clone, Copy, Debug)]
pub enum Place {
    Anywhere,
    At(usize),
    Within { lowest: usize, highest: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Asked,
    Taken,
    NoRoom,
    NotReserved,
    NotCommitted,
    Stores,
    Gone,
    Shape,
    Pinned,
    Kernel(i32),
}

impl Refused {
    pub fn errno(self) -> i32 {
        match self {
            Refused::Taken => 17,
            Refused::NoRoom => 12,
            Refused::Pinned => 16,
            Refused::Kernel(e) => e,
            _ => 22,
        }
    }

    fn kernel() -> Refused {
        Refused::Kernel(
            io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(5),
        )
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::Asked => write!(f, "not a range of whole pages, or not aligned as asked"),
            Refused::Taken => write!(f, "something is mapped there"),
            Refused::NoRoom => write!(f, "no room of that size and alignment"),
            Refused::NotReserved => write!(f, "not inside one reservation of the table"),
            Refused::NotCommitted => write!(f, "a page there is not committed"),
            Refused::Stores => write!(f, "pages of a store are shown there"),
            Refused::Gone => write!(f, "a page of the store was given back"),
            Refused::Shape => write!(f, "the reservations do not have the shape the call needs"),
            Refused::Pinned => write!(f, "a pin holds the pages there"),
            Refused::Kernel(e) => write!(f, "{}", io::Error::from_raw_os_error(*e)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Released {
    Now,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reservation {
    pub range: Range<usize>,
    pub owner: Owner,
    pub shell: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub reservation: Reservation,
    pub run: Range<usize>,
    pub state: State,
    pub access: Access,
    pub source: Source,
    pub method: dirty::Method,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Anonymous {
    pub title: usize,
    pub image: usize,
    pub ours: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub range: Range<usize>,
    pub state: State,
    pub access: Access,
    pub source: Source,
    pub method: dirty::Method,
    pub owner: Owner,
    pub shell: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Store(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ram,
    Card,
}

#[derive(Clone, Debug)]
pub struct Pages {
    pub kind: Kind,
    pub fd: crate::BackingHandle,
    pub ours: bool,
    pub bytes: usize,
    pub grain: usize,
    pub offsets: Vec<Option<u64>>,
    pub whole: bool,
    pub window: bool,
    /// Its pages are card memory with a home there, which Windows has none of.
    pub homed: bool,
}

#[derive(Debug)]
pub struct Mapping {
    at: usize,
    len: usize,
    readable: bool,
    writable: bool,
}

impl Mapping {
    pub fn anonymous(len: usize, access: Access) -> io::Result<Mapping> {
        let len = len
            .checked_next_multiple_of(page_size())
            .filter(|&l| l > 0)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: fresh anonymous VirtualAlloc allocation.
        let at = unsafe {
            winapi::VirtualAlloc(
                std::ptr::null_mut(),
                len,
                winapi::MEM_RESERVE | winapi::MEM_COMMIT,
                access.bits(),
            )
        };
        if at.is_null() {
            return Err(io::Error::last_os_error());
        }
        let readable = matches!(access, Access::Read | Access::ReadWrite);
        let writable = access == Access::ReadWrite;
        Ok(Mapping {
            at: at as usize,
            len,
            readable,
            writable,
        })
    }

    pub fn protect(&mut self, range: Range<usize>, access: Access) -> io::Result<()> {
        if range.start > range.end || range.end > self.len {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let mut old = 0u32;
        // SAFETY: range lies inside our owned VirtualAlloc mapping.
        let ok = unsafe {
            winapi::VirtualProtect(
                (self.at + range.start) as *mut c_void,
                range.len(),
                access.bits(),
                &mut old,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if matches!(access, Access::ReadExecute | Access::ReadWriteExecute) {
            // SAFETY: ensures I-cache coherency on modified/executable pages.
            unsafe {
                winapi::FlushInstructionCache(
                    winapi::GetCurrentProcess(),
                    (self.at + range.start) as *const c_void,
                    range.len(),
                );
            }
        }
        let (r, w) = (
            matches!(access, Access::Read | Access::ReadWrite),
            access == Access::ReadWrite,
        );
        if range == (0..self.len) {
            (self.readable, self.writable) = (r, w);
        } else {
            self.readable &= r;
            self.writable &= w;
        }
        Ok(())
    }

    pub fn addr(&self) -> usize {
        self.at
    }

    pub fn as_slice(&self) -> Option<&[u8]> {
        self.readable
            .then(|| unsafe { std::slice::from_raw_parts(self.at as *const u8, self.len) })
    }

    pub fn as_mut_slice(&mut self) -> Option<&mut [u8]> {
        self.writable
            .then(|| unsafe { std::slice::from_raw_parts_mut(self.at as *mut u8, self.len) })
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: releases our exact VirtualAlloc region.
        unsafe { winapi::VirtualFree(self.at as *mut c_void, 0, winapi::MEM_RELEASE) };
    }
}

pub type Left = Vec<(Range<usize>, i32)>;

pub fn reprotect(parts: &[(Range<usize>, i32)]) -> Result<(), (io::Error, Left)> {
    let mut first = None;
    let mut refused = Vec::new();
    for (range, prot) in parts {
        let mut old = 0u32;
        // SAFETY: restores previously queried page protection.
        let ok = unsafe {
            winapi::VirtualProtect(
                range.start as *mut c_void,
                range.len(),
                *prot as u32,
                &mut old,
            )
        };
        if ok == 0 {
            first.get_or_insert_with(io::Error::last_os_error);
            refused.push((range.clone(), *prot));
        }
    }
    first.map_or(Ok(()), |e| Err((e, refused)))
}

#[derive(Debug)]
pub struct PatchError {
    pub source: io::Error,
    pub written: bool,
    pub left: Left,
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.source)?;
        if self.written {
            f.write_str(", after the bytes went in")?;
        }
        Ok(())
    }
}

impl std::error::Error for PatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// The access Windows gives the page at `at`, for memory the table does not hold. `None` where
/// nothing is committed.
pub fn kernel_access(at: usize) -> Option<Access> {
    let mut mbi = winapi::MEMORY_BASIC_INFORMATION::default();
    // SAFETY: valid out-pointer; any address may be queried.
    let got = unsafe { winapi::VirtualQuery(at as *const c_void, &mut mbi, size_of::<winapi::MEMORY_BASIC_INFORMATION>()) };
    (got != 0 && mbi.State == winapi::MEM_COMMIT).then(|| Access::from_win(mbi.Protect))
}

fn query_protections(pages: &Range<usize>) -> io::Result<Vec<(Range<usize>, i32)>> {
    let mut out = Vec::new();
    let mut at = pages.start;
    while at < pages.end {
        let mut mbi = winapi::MEMORY_BASIC_INFORMATION::default();
        // SAFETY: valid out-pointer.
        if unsafe {
            winapi::VirtualQuery(
                at as *const c_void,
                &mut mbi,
                size_of::<winapi::MEMORY_BASIC_INFORMATION>(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let end = (mbi.BaseAddress as usize)
            .saturating_add(mbi.RegionSize)
            .min(pages.end);
        if end <= at {
            break;
        }
        out.push((at..end, mbi.Protect as i32));
        at = end;
    }
    Ok(out)
}

/// What the system has each part of `pages` protected as.
pub fn kernel_protections(pages: &Range<usize>) -> io::Result<Vec<(Range<usize>, i32)>> {
    query_protections(pages)
}

/// # Safety
/// Caller guarantees exclusive mutation rights to the bytes during `f`.
pub unsafe fn patch<R>(at: usize, len: usize, f: impl FnOnce(&mut [u8]) -> R) -> io::Result<R> {
    unsafe { patch_reporting(at, len, f) }.map_err(|e| e.source)
}

/// # Safety
/// As [`patch`].
pub unsafe fn patch_reporting<R>(
    at: usize,
    len: usize,
    f: impl FnOnce(&mut [u8]) -> R,
) -> Result<R, PatchError> {
    let refused = |source| PatchError {
        source,
        written: false,
        left: Vec::new(),
    };
    if len == 0 {
        return Ok(f(unsafe {
            std::slice::from_raw_parts_mut(NonNull::dangling().as_ptr(), 0)
        }));
    }
    let page = page_size();
    let end = at
        .checked_add(len)
        .ok_or_else(|| refused(io::Error::from(io::ErrorKind::InvalidInput)))?;
    let pages = (at & !(page - 1))..end.div_ceil(page) * page;
    let before = query_protections(&pages).map_err(refused)?;
    let mut old = 0u32;
    // SAFETY: temporarily grants RWX to perform the code/data patch.
    if unsafe {
        winapi::VirtualProtect(
            pages.start as *mut c_void,
            pages.len(),
            winapi::PAGE_EXECUTE_READWRITE,
            &mut old,
        )
    } == 0
    {
        return Err(refused(io::Error::last_os_error()));
    }
    let out = f(unsafe { std::slice::from_raw_parts_mut(at as *mut u8, len) });
    // SAFETY: flush Intel instruction cache after patching executable code.
    unsafe {
        winapi::FlushInstructionCache(winapi::GetCurrentProcess(), at as *const c_void, len);
    }
    reprotect(&before).map_err(|(source, left)| PatchError {
        source,
        written: true,
        left,
    })?;
    Ok(out)
}

pub fn code(bytes: &[u8]) -> io::Result<NonNull<u8>> {
    code_with_data(bytes, 0).map(|(c, _)| c)
}

pub fn code_with_data(bytes: &[u8], data: usize) -> io::Result<(NonNull<u8>, NonNull<u8>)> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    if bytes.is_empty() {
        return Err(invalid());
    }
    let page = page_size();
    let code_len = bytes.len().next_multiple_of(page);
    let total = code_len
        .checked_add(data.next_multiple_of(page))
        .ok_or_else(invalid)?;
    let mut mapping = Mapping::anonymous(total, Access::ReadWrite)?;
    mapping.as_mut_slice().ok_or_else(invalid)?[..bytes.len()].copy_from_slice(bytes);
    mapping.protect(0..code_len, Access::ReadExecute)?;
    let addr = std::mem::ManuallyDrop::new(mapping).addr();
    Ok((
        NonNull::new(addr as *mut u8).ok_or_else(invalid)?,
        NonNull::new((addr + code_len) as *mut u8).ok_or_else(invalid)?,
    ))
}

const REACH: usize = 1 << 31;

pub fn near(range: Range<usize>, len: usize) -> io::Result<NonNull<u8>> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let len = len
        .checked_next_multiple_of(PAGE)
        .filter(|&l| l > 0 && range.start <= range.end)
        .ok_or_else(invalid)?;
    let lowest = range.end.saturating_sub(REACH).max(ALLOC_GRANULARITY);
    let highest = range.start.checked_add(REACH).ok_or_else(invalid)?;
    let refused = |r: Refused| io::Error::from_raw_os_error(r.errno());
    let base = reserve(
        Place::Within { lowest, highest },
        len,
        ALLOC_GRANULARITY,
        Owner::Ours,
    )
    .map_err(refused)?;
    if let Err(e) = commit(base, len, Access::ReadWrite) {
        let _ = release(base);
        return Err(refused(e));
    }
    NonNull::new(base as *mut u8).ok_or_else(invalid)
}

pub fn seal(at: NonNull<u8>, len: usize) -> io::Result<()> {
    // Match near's allocation even when the caller supplies the emitted byte count.
    let len = len.checked_next_multiple_of(PAGE).filter(|&n| n != 0)
        .ok_or(io::ErrorKind::InvalidInput)?;
    protect(at.as_ptr() as usize, len, Access::ReadExecute)
        .map(|_| ())
        .map_err(|r| io::Error::from_raw_os_error(r.errno()))
}

pub fn unmap_near(at: NonNull<u8>) {
    let _ = release(at.as_ptr() as usize);
}

// ============================================================================
// Reservation table, placeholders, and store views
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Run {
    end: usize,
    state: State,
    access: Access,
    source: Source,
    method: dirty::Method,
    published: bool,
}

struct ResEntry {
    end: usize,
    owner: Owner,
    shell: u64,
    uses_placeholder: bool,
    write_watch: bool,
    watched: Option<dirty::Faults>,
    runs: BTreeMap<usize, Run>,
}

/// Memory of a card, which only its driver maps: whole, and at one address at a time.
pub trait Placed: Send + Sync + fmt::Debug {
    fn bytes(&self) -> usize;
    /// Where its driver has it mapped, for as long as it lives.
    fn home(&self) -> usize;
    /// It is about to be shown there.
    fn landed(&self);
    /// It is shown no more; it stays where it is until it is freed.
    fn hidden(&self);
}

struct Stored {
    placed: Option<std::sync::Arc<dyn Placed>>,
    pages: Pages,
    window: Vec<WindowSlot>,
    shown: Vec<usize>,
}

#[derive(Default)]
pub struct Table {
    reservations: BTreeMap<usize, ResEntry>,
    stores: BTreeMap<u32, Stored>,
    next_store: u32,
    pins: BTreeMap<usize, u32>,
    next_shell: u64,
    /// What was mapped or unmapped last, by the store generation it made.
    changes: std::collections::VecDeque<(u64, Range<usize>)>,
    /// The generation of the last change `changes` no longer holds.
    forgotten: u64,
    /// Answers of `aliases`, each with the generation it was true at.
    aliases: std::collections::HashMap<(usize, usize), (u64, Vec<Range<usize>>)>,
    /// Stretches of reservations where a driver's memory is that the title is not shown: base and bytes.
    lent: BTreeMap<usize, usize>,
}

impl Table {
    fn lent_in(&self, at: usize, len: usize) -> impl Iterator<Item = usize> + '_ {
        let end = at.saturating_add(len);
        self.lent.range(..end).filter(move |&(&from, &bytes)| from + bytes > at).map(|(&from, _)| from)
    }
}

const CHANGES_KEPT: usize = 4096;
const ALIASES_KEPT: usize = 256;

type StorePages = (Store, Range<u64>, Range<usize>);

/// Adds the parts of the run at `at` that show pages of `asked` somewhere else.
fn shown_too(asked: &[StorePages], source: Source, at: Range<usize>, out: &mut Vec<Range<usize>>) {
    let Source::Store { store, offset: from } = source else { return };
    for (_, pages, shown) in asked.iter().filter(|(other, ..)| *other == store) {
        let (low, high) = (from.max(pages.start), (from + at.len() as u64).min(pages.end));
        if low < high {
            let start = at.start + (low - from) as usize;
            if !shown.contains(&start) {
                out.push(start..at.start + (high - from) as usize);
            }
        }
    }
}

static TABLE: Mutex<Option<Table>> = Mutex::new(None);
static STORE_GENERATION: AtomicU64 = AtomicU64::new(0);

fn lock_table() -> MutexGuard<'static, Option<Table>> {
    let mut g = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(Table::default());
    }
    g
}

/// Runs `f` while no other thread can change the table.
pub fn with_table_held<R>(f: impl FnOnce() -> R) -> R {
    transact(|_| f())
}

/// The RAM still free, as the system counts it.
pub fn available() -> usize {
    let mut state: winapi::MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    state.dwLength = size_of::<winapi::MEMORYSTATUSEX>() as u32;
    // SAFETY: a struct of the size it says.
    if unsafe { winapi::GlobalMemoryStatusEx(&mut state) } == 0 {
        return 0;
    }
    // What can be committed may run out before the RAM does, but the page file grows when it does.
    let page_file = state.ullTotalPageFile.saturating_sub(state.ullTotalPhys);
    let grows = page_file_most(state.ullTotalPhys).saturating_sub(page_file);
    // (Test) `PENGVIN_TEST_RAM_FREE_MIB=<n>`: as if no more than that were free.
    static MOST: std::sync::LazyLock<u64> =
        std::sync::LazyLock::new(|| std::env::var("PENGVIN_TEST_RAM_FREE_MIB").ok().and_then(|v| v.trim().parse::<u64>().ok()).map_or(u64::MAX, |mib| mib << 20));
    state.ullAvailPhys.min(state.ullAvailPageFile.saturating_add(grows)).min(*MOST) as usize
}

/// Free RAM, what can be committed now, and by how much the page file may still grow.
pub fn room() -> [u64; 3] {
    let mut state: winapi::MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    state.dwLength = size_of::<winapi::MEMORYSTATUSEX>() as u32;
    // SAFETY: a struct of the size it says.
    if unsafe { winapi::GlobalMemoryStatusEx(&mut state) } == 0 {
        return [0; 3];
    }
    let page_file = state.ullTotalPageFile.saturating_sub(state.ullTotalPhys);
    [state.ullAvailPhys, state.ullAvailPageFile, page_file_most(state.ullTotalPhys).saturating_sub(page_file)]
}

/// How large Windows may make the page file: the size set for it, or for one it manages itself three times the RAM, an
/// eighth of the drive at most. Half of the drive's free space stays out of it. 0 when there is none.
fn page_file_most(ram: u64) -> u64 {
    static MOST: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let mut text = [0u16; 1024];
        let mut bytes = size_of_val(&text) as u32;
        const HKEY_LOCAL_MACHINE: usize = 0xFFFF_FFFF_8000_0002;
        const RRF_RT_REG_MULTI_SZ: u32 = 0x20;
        // SAFETY: names that end in 0, and a buffer of the size it says.
        let read = unsafe {
            winapi::RegGetValueW(
                HKEY_LOCAL_MACHINE,
                wide("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management").as_ptr(),
                wide("PagingFiles").as_ptr(),
                RRF_RT_REG_MULTI_SZ,
                std::ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if read != 0 {
            return 0;
        }
        let text = String::from_utf16_lossy(&text[..bytes as usize / 2]);
        let drive_of = |path: &str| {
            let letter = path.chars().next().filter(char::is_ascii_alphabetic);
            letter.map(String::from).or_else(|| std::env::var("SystemDrive").ok()?.get(..1).map(String::from)).unwrap_or_else(|| "C".into())
        };
        text.split('\0').filter(|entry| !entry.trim().is_empty()).map(|entry| {
            let (mut size, mut free) = (0u64, 0u64);
            // SAFETY: a name that ends in 0, and three places to write to.
            unsafe { winapi::GetDiskFreeSpaceExW(wide(&format!("{}:\\", drive_of(entry))).as_ptr(), &mut free, &mut size, std::ptr::null_mut()) };
            page_file_size(entry, ram, size, free)
        }).sum()
    })
}

/// The largest size of the page file of an entry of `PagingFiles`: `?:\pagefile.sys`, `C:\pagefile.sys 0 0` or
/// `C:\pagefile.sys 4096 8192` (MiB).
fn page_file_size(entry: &str, ram: u64, drive: u64, free: u64) -> u64 {
    match entry.rsplit_once(' ').and_then(|(_, most)| most.parse::<u64>().ok()) {
        Some(most) if most != 0 => most << 20,
        _ => (3 * ram).min(drive / 8).min(free / 2),
    }
}

/// The whole machine's: this process has no smaller share of it.
pub fn machine_available() -> usize {
    available()
}

/// (Test) `PENGVIN_TEST_RAM_GIB=<n>`: as if the PC had no more than that.
pub fn total() -> usize {
    static TOTAL: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *TOTAL.get_or_init(|| {
        let mut state: winapi::MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        state.dwLength = size_of::<winapi::MEMORYSTATUSEX>() as u32;
        // SAFETY: a struct of the size it says.
        unsafe { winapi::GlobalMemoryStatusEx(&mut state) };
        let most = std::env::var("PENGVIN_TEST_RAM_GIB").ok().and_then(|gib| gib.parse::<u64>().ok()).map_or(u64::MAX, |gib| gib << 30);
        state.ullTotalPhys.min(most) as usize
    })
}

pub fn kept_free() -> usize {
    (total() / 8 * 3).clamp(4 << 30, 8 << 30)
}

pub fn maps_full() -> Option<u64> {
    None
}

/// Linux's limit on mappings has no counterpart here.
pub fn most_maps() -> Option<u64> {
    None
}

pub fn transact<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    let mut g = lock_table();
    f(g.as_mut().unwrap())
}

fn alloc_placeholder(place: Place, len: usize, align: usize) -> Result<usize, Refused> {
    let low = match place {
        Place::Anywhere => false,
        Place::At(at) => at < LOW_END,
        Place::Within { highest, .. } => highest <= LOW_END,
    };
    // Windows holds parts of the card's addresses below `CARD_START`, so what the card is to see lies above it; the
    // title's descriptor heap asks for "below 4 GiB" and got 0x8800000, which the card could not read.
    let above = match place {
        Place::Anywhere => Some(Place::Within { lowest: CARD_START, highest: SPACE.end }),
        Place::Within { lowest, highest } if lowest < CARD_START && highest > CARD_START => {
            Some(Place::Within { lowest: CARD_START, highest })
        }
        _ => None,
    };
    let make = || {
        match above.map(|above| placeholder(above, len, align)) {
            Some(Err(Refused::NoRoom)) | None => placeholder(place, len, align),
            Some(made) => made,
        }
    };
    if !low {
        let made = make();
        return match (&made, place) {
            (Err(Refused::NoRoom), Place::Within { lowest, highest }) if highest - lowest < 2 * REACH => {
                from_near(lowest, highest, len, align).ok_or(Refused::NoRoom)
            }
            _ => made,
        };
    }
    let ranges = above.into_iter().chain([place]);
    if let Some(at) = from_kept(ranges, len, align) {
        return Ok(at);
    }
    in_low(make)
}

fn placeholder(place: Place, len: usize, align: usize) -> Result<usize, Refused> {
    let align = align.max(ALLOC_GRANULARITY).next_power_of_two();
    let len = len.next_multiple_of(ALLOC_GRANULARITY);
    let (lowest, highest, exact) = match place {
        Place::Anywhere => (SPACE.start, SPACE.end - 1, None),
        Place::At(addr) => {
            if addr == 0 || addr % ALLOC_GRANULARITY != 0 {
                return Err(Refused::Asked);
            }
            (addr, addr.saturating_add(len).saturating_sub(1), Some(addr))
        }
        Place::Within { lowest, highest } => {
            // Near-image allocations can start at any byte. VirtualAlloc2 takes
            // a granularity-aligned interval with an inclusive upper bound.
            let low = lowest.max(ALLOC_GRANULARITY).checked_next_multiple_of(align)
                .ok_or(Refused::NoRoom)?;
            let end = highest & !(ALLOC_GRANULARITY - 1);
            if end.saturating_sub(low) < len {
                return Err(Refused::NoRoom);
            }
            (low, end - 1, None)
        }
    };
    if let Some(va2) = winapi::virtual_alloc2() {
        if let Some(addr) = exact {
            // SAFETY: tries exact placeholder reservation at requested VA.
            let p = unsafe {
                va2(
                    winapi::GetCurrentProcess(),
                    addr as *mut c_void,
                    len,
                    winapi::MEM_RESERVE | winapi::MEM_RESERVE_PLACEHOLDER,
                    winapi::PAGE_NOACCESS,
                    std::ptr::null_mut(),
                    0,
                )
            };
            return if !p.is_null() && p as usize == addr {
                Ok(addr)
            } else {
                Err(Refused::Taken)
            };
        }
        let mut req = winapi::MEM_ADDRESS_REQUIREMENTS {
            LowestStartingAddress: lowest.next_multiple_of(align) as *mut c_void,
            HighestEndingAddress: highest as *mut c_void,
            Alignment: align,
        };
        let mut param = winapi::MEM_EXTENDED_PARAMETER {
            Type: winapi::MEM_EXTENDED_PARAMETER_ADDRESS_REQUIREMENTS,
            Value: (&mut req as *mut winapi::MEM_ADDRESS_REQUIREMENTS) as u64,
        };
        // SAFETY: asks Windows kernel for an aligned placeholder inside `[lowest, highest]`.
        let p = unsafe {
            va2(
                winapi::GetCurrentProcess(),
                std::ptr::null_mut(),
                len,
                winapi::MEM_RESERVE | winapi::MEM_RESERVE_PLACEHOLDER,
                winapi::PAGE_NOACCESS,
                &mut param,
                1,
            )
        };
        if !p.is_null() {
            return Ok(p as usize);
        }
        return Err(Refused::NoRoom);
    }
    // Fallback without VirtualAlloc2 (standard VirtualAlloc).
    let hint = exact.unwrap_or(0) as *mut c_void;
    // SAFETY: standard reservation fallback.
    let p = unsafe { winapi::VirtualAlloc(hint, len, winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) };
    if p.is_null() {
        Err(Refused::NoRoom)
    } else if (p as usize) < lowest
        || (p as usize).saturating_add(len - 1) > highest
        || (exact.is_none() && (p as usize) % align != 0)
    {
        unsafe { winapi::VirtualFree(p, 0, winapi::MEM_RELEASE) };
        Err(if exact.is_some() { Refused::Taken } else { Refused::NoRoom })
    } else {
        Ok(p as usize)
    }
}

fn alloc_write_watch(place: Place, len: usize) -> Result<usize, Refused> {
    let len = len.next_multiple_of(ALLOC_GRANULARITY);
    let hint = match place {
        Place::At(addr) => {
            if addr % ALLOC_GRANULARITY != 0 {
                return Err(Refused::Asked);
            }
            if addr < LOW_END {
                if let Some(at) = from_kept([place].into_iter(), len, ALLOC_GRANULARITY) {
                    // SAFETY: the placeholder just cut out, which nothing uses.
                    unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) };
                    if let Ok(at) = write_watch(place, len, addr as *mut c_void) {
                        return Ok(at);
                    }
                }
                return in_low(|| write_watch(place, len, addr as *mut c_void));
            }
            addr as *mut c_void
        }
        _ => std::ptr::null_mut(),
    };
    write_watch(place, len, hint)
}

fn write_watch(place: Place, len: usize, hint: *mut c_void) -> Result<usize, Refused> {
    // SAFETY: pure anonymous reservation with kernel hardware PTE dirty tracking (`MEM_WRITE_WATCH`).
    let p = unsafe {
        winapi::VirtualAlloc(
            hint,
            len,
            winapi::MEM_RESERVE | winapi::MEM_WRITE_WATCH,
            winapi::PAGE_NOACCESS,
        )
    };
    if p.is_null() {
        return Err(Refused::NoRoom);
    }
    if let Place::At(addr) = place
        && p as usize != addr
    {
        unsafe { winapi::VirtualFree(p, 0, winapi::MEM_RELEASE) };
        return Err(Refused::Taken);
    }
    Ok(p as usize)
}

/// The entries of `map`, which stand apart and in order, that have a part in `range`.
fn touching<'a, V>(
    map: &'a BTreeMap<usize, V>,
    range: &Range<usize>,
    end: impl Fn(&V) -> usize + 'a,
) -> impl Iterator<Item = (&'a usize, &'a V)> + 'a {
    let from = range.start;
    let across = map.range(..from).next_back().filter(|(_, value)| end(value) > from);
    across.into_iter().chain(map.range(from..range.end.max(from)))
}

impl Table {
    pub fn reservation(&self, at: usize) -> Option<Reservation> {
        let (&base, entry) = self.reservations.range(..=at).next_back()?;
        (at < entry.end).then_some(Reservation {
            range: base..entry.end,
            owner: entry.owner,
            shell: entry.shell,
        })
    }

    /// `range` shows other pages of a store from here on.
    fn store_changed(&mut self, range: Range<usize>) {
        let generation = STORE_GENERATION.fetch_add(1, Ordering::Release) + 1;
        if self.changes.len() == CHANGES_KEPT {
            self.forgotten = self.changes.pop_front().map_or(self.forgotten, |(at, _)| at);
        }
        self.changes.push_back((generation, range));
    }

    /// The parts of `range` whose mapping changed after `snapshot` of the generation, in order and
    /// apart; all of it where that is too long ago to tell.
    fn changed_since(&self, range: &Range<usize>, snapshot: u64) -> Vec<Range<usize>> {
        if snapshot < self.forgotten {
            return vec![range.clone()];
        }
        let newer = self.changes.iter().rev().take_while(|(at, _)| *at > snapshot);
        let mut parts: Vec<_> = newer
            .map(|(_, changed)| changed.start.max(range.start)..changed.end.min(range.end))
            .filter(|part| part.start < part.end)
            .collect();
        parts.sort_unstable_by_key(|part| part.start);
        parts.dedup_by(|next, last| {
            let joined = next.start <= last.end;
            if joined {
                last.end = last.end.max(next.end);
            }
            joined
        });
        parts
    }

    /// What the table shows now where a store's pages were mapped or taken away after `snapshot` of the generation:
    /// each place with its rows, in order and apart. `None` where that is too long ago to tell.
    pub fn rows_since(&self, snapshot: u64) -> Option<Vec<(Range<usize>, Vec<Row>)>> {
        (snapshot >= self.forgotten).then(|| {
            let parts = self.changed_since(&(0..usize::MAX), snapshot);
            parts.into_iter().map(|part| (part.clone(), self.over(part))).collect()
        })
    }

    pub fn store_generation() -> u64 {
        STORE_GENERATION.load(Ordering::Acquire)
    }

    pub fn next_reservation(&self, at: usize) -> Option<usize> {
        self.reservations
            .range(at..)
            .next()
            .map(|(&base, _)| base)
    }

    pub fn watched(&self, at: usize) -> Option<(Range<usize>, dirty::Faults)> {
        let (&base, entry) = self.reservations.range(..=at).next_back()?;
        if at >= entry.end {
            return None;
        }
        entry.watched.map(|f| (base..entry.end, f))
    }

    pub fn holds(&self) -> Vec<Range<usize>> {
        vec![SPACE]
    }

    pub fn anonymous(&self, range: Range<usize>) -> Anonymous {
        let mut out = Anonymous::default();
        for (_, entry) in touching(&self.reservations, &range, |entry| entry.end) {
            for (&s, r) in touching(&entry.runs, &range, |run| run.end) {
                if r.state == State::Committed && r.source == Source::Anonymous {
                    let n = r.end.min(range.end) - s.max(range.start);
                    match entry.owner {
                        Owner::Title => out.title += n,
                        Owner::Image => out.image += n,
                        Owner::Ours => out.ours += n,
                    }
                }
            }
        }
        out
    }

    /// The other addresses that show the pages of `range`. A picture of a film is asked about each time it is decoded, so
    /// the answer is kept, and later only what was mapped since is looked at.
    pub fn aliases(&mut self, range: Range<usize>) -> Vec<Range<usize>> {
        let now = Self::store_generation();
        let had = self.aliases.remove(&(range.start, range.end));
        let out = match had {
            Some((then, known)) if then == now => known,
            Some((then, known)) if then >= self.forgotten => {
                let changed = self.changed_since(&(0..usize::MAX), then);
                if changed.iter().any(|part| part.start < range.end && range.start < part.end) {
                    self.find_aliases(range.clone())
                } else {
                    self.aliases_since(range.clone(), known, &changed)
                }
            }
            _ => self.find_aliases(range.clone()),
        };
        if self.aliases.len() >= ALIASES_KEPT {
            self.aliases.clear();
        }
        self.aliases.insert((range.start, range.end), (now, out.clone()));
        out
    }

    /// `known` without what `changed` took away, and with what is mapped there now.
    fn aliases_since(&self, range: Range<usize>, known: Vec<Range<usize>>, changed: &[Range<usize>]) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        for mut left in known {
            for part in changed {
                if part.end <= left.start {
                    continue;
                }
                if part.start >= left.end {
                    break;
                }
                if left.start < part.start {
                    out.push(left.start..part.start);
                }
                left.start = part.end.min(left.end);
            }
            if left.start < left.end {
                out.push(left);
            }
        }
        let asked = self.store_pages(range);
        for row in changed.iter().flat_map(|part| self.over(part.clone())) {
            shown_too(&asked, row.source, row.range, &mut out);
        }
        out
    }

    fn find_aliases(&self, range: Range<usize>) -> Vec<Range<usize>> {
        let asked = self.store_pages(range);
        let mut out = Vec::new();
        if !asked.is_empty() {
            for (&at, run) in self.reservations.values().flat_map(|entry| &entry.runs) {
                shown_too(&asked, run.source, at..run.end, &mut out);
            }
        }
        out
    }

    /// The store pages under `range`, with where they are shown there.
    fn store_pages(&self, range: Range<usize>) -> Vec<StorePages> {
        let mut asked: Vec<StorePages> = Vec::new();
        for row in self.over(range) {
            let Source::Store { store, offset } = row.source else { continue };
            let end = offset + row.range.len() as u64;
            match asked.last_mut() {
                Some((last, pages, at)) if *last == store && pages.end == offset && at.end == row.range.start => {
                    (pages.end, at.end) = (end, row.range.end);
                }
                _ => asked.push((store, offset..end, row.range)),
            }
        }
        asked
    }

    pub fn over(&self, range: Range<usize>) -> Vec<Row> {
        let mut out = Vec::new();
        for (_, entry) in touching(&self.reservations, &range, |entry| entry.end) {
            for (&start, run) in touching(&entry.runs, &range, |run| run.end) {
                out.push(Row {
                    range: start.max(range.start)..run.end.min(range.end),
                    state: run.state,
                    access: run.access,
                    source: run.source.skip(range.start.saturating_sub(start)),
                    method: run.method,
                    owner: entry.owner,
                    shell: entry.shell,
                });
            }
        }
        out
    }

    pub fn reserve(
        &mut self,
        place: Place,
        len: usize,
        align: usize,
        owner: Owner,
        shell: u64,
    ) -> Result<usize, Refused> {
        if len == 0 || len % PAGE != 0 {
            return Err(Refused::Asked);
        }
        let aligned_len = len.next_multiple_of(ALLOC_GRANULARITY);
        let base = alloc_placeholder(place, aligned_len, align)?;
        let uses_placeholder = winapi::virtual_alloc2().is_some();
        let mut runs = BTreeMap::new();
        runs.insert(
            base,
            Run {
                end: base + aligned_len,
                state: State::Reserved,
                access: Access::None,
                source: Source::Nothing,
                method: dirty::Method::Faults,
                published: true,
            },
        );
        self.reservations.insert(
            base,
            ResEntry {
                end: base + aligned_len,
                owner,
                shell,
                uses_placeholder,
                write_watch: false,
                watched: None,
                runs,
            },
        );
        Ok(base)
    }

    pub fn reserve_write_watch(
        &mut self,
        place: Place,
        len: usize,
        owner: Owner,
        shell: u64,
    ) -> Result<usize, Refused> {
        if len == 0 || len % PAGE != 0 {
            return Err(Refused::Asked);
        }
        let aligned_len = len.next_multiple_of(ALLOC_GRANULARITY);
        let base = alloc_write_watch(place, aligned_len)?;
        let mut runs = BTreeMap::new();
        runs.insert(
            base,
            Run {
                end: base + aligned_len,
                state: State::Reserved,
                access: Access::None,
                source: Source::Nothing,
                method: dirty::Method::Kernel,
                published: true,
            },
        );
        self.reservations.insert(
            base,
            ResEntry {
                end: base + aligned_len,
                owner,
                shell,
                uses_placeholder: false,
                write_watch: true,
                watched: None,
                runs,
            },
        );
        Ok(base)
    }

    pub fn split(&mut self, range: Range<usize>) -> Result<(), Refused> {
        let Some((&base, entry)) = self.reservations.range(..=range.start).next_back() else {
            return Err(Refused::NotReserved);
        };
        if range.start >= range.end || range.end > entry.end {
            return Err(Refused::Shape);
        }
        if range.start == base && range.end == entry.end {
            return Ok(());
        }
        // Card memory the driver mapped lies there whole already: the title takes the rest of it in steps.
        if entry.runs.values().any(|run| run.end > range.start && matches!(run.source, Source::Store { store, .. } if self.stores.get(&store.0).is_some_and(|s| s.placed.is_some()))) {
            return Ok(());
        }
        let old = self.reservations.remove(&base).unwrap();
        if old.watched.is_some() {
            dirty::forget_range(base, old.end);
        }
        if old.uses_placeholder && winapi::virtual_alloc2().is_some() {
            let g_start = range.start;
            let g_len = range.end - range.start;
            if g_start % ALLOC_GRANULARITY == 0 && g_len % ALLOC_GRANULARITY == 0 {
                // SAFETY: splits an existing free placeholder into sub-placeholders.
                unsafe {
                    winapi::VirtualFree(
                        g_start as *mut c_void,
                        g_len,
                        winapi::MEM_RELEASE | winapi::MEM_PRESERVE_PLACEHOLDER,
                    );
                }
            }
        }
        let mut pieces = Vec::new();
        if base < range.start {
            pieces.push(base..range.start);
        }
        pieces.push(range.clone());
        if range.end < old.end {
            pieces.push(range.end..old.end);
        }
        let method = if old.write_watch {
            dirty::Method::Kernel
        } else {
            dirty::Method::Faults
        };
        for piece in pieces {
            let mut runs = BTreeMap::new();
            runs.insert(
                piece.start,
                Run {
                    end: piece.end,
                    state: State::Reserved,
                    access: Access::None,
                    source: Source::Nothing,
                    method,
                    published: true,
                },
            );
            self.reservations.insert(
                piece.start,
                ResEntry {
                    end: piece.end,
                    owner: old.owner,
                    shell: old.shell,
                    uses_placeholder: old.uses_placeholder,
                    write_watch: old.write_watch,
                    watched: None,
                    runs,
                },
            );
        }
        Ok(())
    }

    pub fn join(&mut self, range: Range<usize>) -> Result<(), Refused> {
        if range.start >= range.end {
            return Err(Refused::Asked);
        }
        let keys: Vec<usize> = self
            .reservations
            .range(range.start..range.end)
            .map(|(&k, _)| k)
            .collect();
        if keys.is_empty() {
            return Err(Refused::NotReserved);
        }
        let first_base = keys[0];
        let last_end = self.reservations[keys.last().unwrap()].end;
        if first_base != range.start || last_end != range.end {
            return Err(Refused::Shape);
        }
        let first = self.reservations.get(&first_base).unwrap();
        let owner = first.owner;
        let shell = first.shell;
        let uses_placeholder = first.uses_placeholder;
        let write_watch = first.write_watch;
        for &k in &keys {
            let old = self.reservations.remove(&k).unwrap();
            if old.watched.is_some() {
                dirty::forget_range(k, old.end);
            }
        }
        if uses_placeholder && winapi::virtual_alloc2().is_some() {
            // SAFETY: coalesces adjacent free placeholders back into one.
            unsafe {
                winapi::VirtualFree(
                    range.start as *mut c_void,
                    range.end - range.start,
                    winapi::MEM_RELEASE | winapi::MEM_COALESCE_PLACEHOLDERS,
                );
            }
        }
        let mut runs = BTreeMap::new();
        runs.insert(
            range.start,
            Run {
                end: range.end,
                state: State::Reserved,
                access: Access::None,
                source: Source::Nothing,
                method: if write_watch {
                    dirty::Method::Kernel
                } else {
                    dirty::Method::Faults
                },
                published: true,
            },
        );
        self.reservations.insert(
            range.start,
            ResEntry {
                end: range.end,
                owner,
                shell,
                uses_placeholder,
                write_watch,
                watched: None,
                runs,
            },
        );
        Ok(())
    }

    pub fn mark(&mut self, base: usize, shell: u64) -> Result<(), Refused> {
        let entry = self
            .reservations
            .get_mut(&base)
            .ok_or(Refused::NotReserved)?;
        entry.shell = shell;
        Ok(())
    }

    pub fn commit(&mut self, at: usize, len: usize, access: Access) -> Result<(), Refused> {
        if len == 0 || at % PAGE != 0 || len % PAGE != 0 {
            return Err(Refused::Asked);
        }
        let end = at.checked_add(len).ok_or(Refused::Asked)?;
        let Some((&base, entry)) = self.reservations.range(..=at).next_back() else {
            return Err(Refused::NotReserved);
        };
        if end > entry.end {
            return Err(Refused::NotReserved);
        }
        let uses_placeholder = entry.uses_placeholder;
        let write_watch = entry.write_watch;
        // An image's pages change their access one by one.
        let plain = uses_placeholder && !write_watch && entry.watched.is_none() && entry.owner == Owner::Title;
        let run = Run {
            end,
            state: State::Committed,
            access,
            source: Source::Anonymous,
            method: if write_watch { dirty::Method::Kernel } else { dirty::Method::Faults },
            published: true,
        };
        if large::take(at..end, plain && access == Access::ReadWrite) {
            for part in large::small_parts(at..end) {
                // SAFETY: placeholders of ours beside the large pages, or memory of ours already.
                if !unsafe { commit_small(part, access) } {
                    return Err(Refused::kernel());
                }
            }
            self.set_run(base, at, end, run);
            return Ok(());
        }
        if uses_placeholder && let Some(va2) = winapi::virtual_alloc2() {
            let g_start = at & !(ALLOC_GRANULARITY - 1);
            let g_end = end.next_multiple_of(ALLOC_GRANULARITY).min(entry.end);
            let mut mbi = winapi::MEMORY_BASIC_INFORMATION::default();
            // SAFETY: checks whether this chunk is still a placeholder.
            unsafe {
                winapi::VirtualQuery(
                    g_start as *const c_void,
                    &mut mbi,
                    size_of::<winapi::MEMORY_BASIC_INFORMATION>(),
                );
            }
            // What was shown in parts lies there in parts.
            if mbi.State == winapi::MEM_RESERVE && mbi.RegionSize < g_end - g_start {
                let _ = gather_placeholders(g_start, g_end - g_start);
            }
            if mbi.State == winapi::MEM_RESERVE && mbi.RegionSize > g_end - g_start {
                // SAFETY: splits placeholder boundary.
                unsafe {
                    winapi::VirtualFree(
                        g_start as *mut c_void,
                        g_end - g_start,
                        winapi::MEM_RELEASE | winapi::MEM_PRESERVE_PLACEHOLDER,
                    );
                }
            }
            if mbi.State == winapi::MEM_RESERVE {
                // SAFETY: converts placeholder to private MEM_RESERVE so VirtualAlloc(MEM_COMMIT) works.
                let _ = unsafe {
                    va2(
                        winapi::GetCurrentProcess(),
                        g_start as *mut c_void,
                        g_end - g_start,
                        winapi::MEM_RESERVE | winapi::MEM_REPLACE_PLACEHOLDER,
                        winapi::PAGE_NOACCESS,
                        std::ptr::null_mut(),
                        0,
                    )
                };
            }
        }
        // SAFETY: commits the requested 4 KiB pages inside our reservation.
        let p = unsafe {
            winapi::VirtualAlloc(
                at as *mut c_void,
                len,
                winapi::MEM_COMMIT,
                access.bits(),
            )
        };
        // SAFETY: as above, allocation by allocation.
        if p.is_null() && !(uses_placeholder && unsafe { commit_small(at..end, access) }) {
            return Err(Refused::kernel());
        }
        self.set_run(
            base,
            at,
            end,
            Run {
                end,
                state: State::Committed,
                access,
                source: Source::Anonymous,
                method: if write_watch {
                    dirty::Method::Kernel
                } else {
                    dirty::Method::Faults
                },
                published: true,
            },
        );
        Ok(())
    }

    pub fn decommit(&mut self, at: usize, len: usize) -> Result<(), Refused> {
        if len == 0 || at % PAGE != 0 || len % PAGE != 0 {
            return Err(Refused::Asked);
        }
        let end = at.checked_add(len).ok_or(Refused::Asked)?;
        let Some((&base, entry)) = self.reservations.range(..=at).next_back() else {
            return Err(Refused::NotReserved);
        };
        if end > entry.end {
            return Err(Refused::NotReserved);
        }
        let method = if entry.write_watch {
            dirty::Method::Kernel
        } else {
            dirty::Method::Faults
        };
        for part in large::give_back(at..end) {
            let mut at = part.start;
            while at < part.end {
                let info = view_region(at)?;
                let stop = (info.BaseAddress as usize + info.RegionSize).min(part.end);
                // SAFETY: decommits pages inside our owned reservation, one allocation at a time.
                if info.State == winapi::MEM_COMMIT && unsafe { winapi::VirtualFree(at as *mut c_void, stop - at, winapi::MEM_DECOMMIT) } == 0 {
                    return Err(Refused::kernel());
                }
                at = stop;
            }
        }
        self.set_run(
            base,
            at,
            end,
            Run {
                end,
                state: State::Reserved,
                access: Access::None,
                source: Source::Nothing,
                method,
                published: true,
            },
        );
        Ok(())
    }

    fn set_run(&mut self, base: usize, start: usize, end: usize, new_run: Run) {
        let Some(entry) = self.reservations.get_mut(&base) else {
            return;
        };
        let overlapping: Vec<(usize, Run)> =
            touching(&entry.runs, &(start..end), |run| run.end).map(|(&s, &r)| (s, r)).collect();
        for (s, r) in overlapping {
            entry.runs.remove(&s);
            if s < start {
                entry.runs.insert(s, Run { end: start, ..r });
            }
            if r.end > end {
                let mut right = r;
                if let Source::Store { offset, .. } = &mut right.source {
                    *offset += (end - s) as u64;
                }
                entry.runs.insert(end, right);
            }
        }
        entry.runs.insert(start, Run { end, ..new_run });
        if entry.watched.is_some() && !entry.write_watch {
            dirty::changed(base, start, end, new_run);
        }
    }
}

/// Commits `part`, whatever allocations it lies in.
///
/// # Safety
/// Memory or placeholders of a reservation of ours.
unsafe fn commit_small(part: Range<usize>, access: Access) -> bool {
    let Some(va2) = winapi::virtual_alloc2() else { return false };
    let (mut at, end) = (part.start, part.end);
    while at < end {
        let Ok(info) = view_region(at) else { return false };
        let stop = (info.BaseAddress as usize + info.RegionSize).min(end);
        // SAFETY: the caller's; a placeholder is cut to whole granules and becomes a plain reservation first. Where it is
        // one already both calls fail and change nothing.
        unsafe {
            if info.State == winapi::MEM_RESERVE {
                let low = at & !(ALLOC_GRANULARITY - 1);
                let high = stop.next_multiple_of(ALLOC_GRANULARITY).min(info.BaseAddress as usize + info.RegionSize);
                winapi::VirtualFree(low as *mut c_void, high - low, winapi::MEM_RELEASE | winapi::MEM_PRESERVE_PLACEHOLDER);
                va2(winapi::GetCurrentProcess(), low as *mut c_void, high - low, winapi::MEM_RESERVE | winapi::MEM_REPLACE_PLACEHOLDER,
                    winapi::PAGE_NOACCESS, std::ptr::null_mut(), 0);
            }
            if winapi::VirtualAlloc(at as *mut c_void, stop - at, winapi::MEM_COMMIT, access.bits()).is_null() {
                return false;
            }
        }
        at = stop;
    }
    true
}

pub fn reserve(place: Place, len: usize, align: usize, owner: Owner) -> Result<usize, Refused> {
    transact(|t| {
        t.next_shell += 1;
        let shell = t.next_shell;
        t.reserve(place, len, align, owner, shell)
    })
}

/// Reserves pure anonymous memory backed by Windows `MEM_WRITE_WATCH` so dirty-page
/// queries use kernel PTE dirty bits via `GetWriteWatch` with zero page faults.
pub fn reserve_write_watch(place: Place, len: usize, owner: Owner) -> Result<usize, Refused> {
    transact(|t| {
        t.next_shell += 1;
        let shell = t.next_shell;
        t.reserve_write_watch(place, len, owner, shell)
    })
}

pub fn commit(at: usize, len: usize, access: Access) -> Result<(), Refused> {
    clear_lent(at, len);
    transact(|t| t.commit(at, len, access))
}

pub fn decommit(at: usize, len: usize) -> Result<(), Refused> {
    transact(|t| t.decommit(at, len))
}

/// [`decommit`], after which memory can be shown in the range again: plain memory that took a placeholder's place stays
/// a reservation of its own when its pages go, and Windows shows nothing in one.
pub fn decommit_for_views(at: usize, len: usize) -> Result<(), Refused> {
    transact(|t| {
        t.decommit(at, len)?;
        if !t.reservations.range(..=at).next_back().is_some_and(|(_, entry)| entry.uses_placeholder) {
            return Ok(());
        }
        let mut now = at;
        while now < at + len {
            let info = view_region(now)?;
            let (from, bytes) = (info.BaseAddress as usize, info.RegionSize);
            let whole = info.State == winapi::MEM_RESERVE && info.AllocationBase as usize == from && from >= at && from + bytes <= at + len
                && view_region(from + bytes)?.AllocationBase != info.AllocationBase;
            if whole {
                // Refused, and nothing changed, where it is a placeholder already.
                let _ = preserve_placeholder(from, bytes);
            }
            now = from + bytes;
        }
        Ok(())
    })
}

pub fn protect(at: usize, len: usize, access: Access) -> Result<Access, Refused> {
    if len == 0 || at % PAGE != 0 || len % PAGE != 0 {
        return Err(Refused::Asked);
    }
    // A large page keeps its access, which allows everything: only the table learns of the new one.
    let mut before = None;
    for part in large::small_parts(at..at + len) {
        let mut old = 0u32;
        // SAFETY: updates protection on valid pages.
        if unsafe { winapi::VirtualProtect(part.start as *mut c_void, part.len(), access.bits(), &mut old) } == 0 {
            let why = Refused::kernel();
            if large::any() {
                static TOLD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                if TOLD.fetch_add(1, Ordering::Relaxed) < 8 {
                    tracing::warn!(at = format_args!("{at:#x}"), kb = len >> 10, ?access, error = %why, "large pages: an access did not change");
                }
            }
            return Err(why);
        }
        if part.start == at {
            before = Some(Access::from_win(old));
        }
    }
    let before = match before {
        Some(access) => access,
        None => query(at).map_or(access, |info| info.access),
    };
    if matches!(access, Access::ReadExecute | Access::ReadWriteExecute) {
        // SAFETY: flush I-cache when granting execute permission.
        unsafe { winapi::FlushInstructionCache(winapi::GetCurrentProcess(), at as *const _, len) };
    }
    let end = at + len;
    transact(|t| {
        if let Some((&base, entry)) = t.reservations.range(..=at).next_back()
            && end <= entry.end
            && let Some((_, &run)) = entry.runs.range(..=at).next_back()
        {
            t.set_run(base, at, end, Run { end, access, ..run });
        }
    });
    Ok(before)
}

impl Table {
    pub fn release(&mut self, base: usize) -> Result<Released, Refused> {
        let Some(entry) = self.reservations.get(&base) else {
            return Err(Refused::NotReserved);
        };
        if entry.runs.values().any(|r| r.source.shown()) {
            return Err(Refused::Stores);
        }
        let (from, end) = (base, entry.end);
        let lent: Vec<Range<usize>> = self.lent_in(from, end - from).map(|at| at..at + self.lent[&at]).collect();
        if !lent.is_empty() {
            // The driver's memory there is freed by its owner, who finds it no longer lent; the rest goes now.
            for range in &lent {
                self.lent.remove(&range.start);
            }
            LENT.store(self.lent.len(), Ordering::Release);
            let mut at = from;
            while at < end {
                // It looks like private memory of ours.
                if let Some(range) = lent.iter().find(|range| range.contains(&at)) {
                    at = range.end;
                    continue;
                }
                let info = view_region(at)?;
                if info.State != winapi::MEM_FREE && info.AllocationBase as usize == at {
                    // SAFETY: a placeholder or private memory of this reservation, which is being released.
                    unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) };
                }
                at = info.BaseAddress as usize + info.RegionSize;
            }
            self.reservations.remove(&base);
            dirty::forget_range(from, end);
            keep_low_again(from);
            return Ok(Released::Now);
        }
        // A 4 MiB-aligned reservation can end in padding after its last
        // section view. MEM_RELEASE at the base releases only the first
        // placeholder, so rejoin the unused tail before giving it back.
        if entry.uses_placeholder && entry.runs.values().all(|r| r.state == State::Reserved) {
            join_placeholders(base, entry.end - base)?;
            let mut held = LOW.lock().unwrap_or_else(|e| e.into_inner());
            if entry.end <= LOW_END && !held.is_empty() {
                // Straight back to what is kept, never free in between.
                held.push((base, entry.end - base));
                join_kept(&mut held);
                drop(held);
                let entry = self.reservations.remove(&base).unwrap();
                dirty::forget_range(base, entry.end);
                return Ok(Released::Now);
            }
        }
        // Commits cut a placeholder into several allocations, large pages into more: each is given back.
        let mut at = base;
        while at < end {
            let info = view_region(at)?;
            // SAFETY: no live section views remain at these allocations of ours.
            if info.State != winapi::MEM_FREE && info.AllocationBase as usize == at
                && unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) } == 0
            {
                return Err(Refused::kernel());
            }
            at = info.BaseAddress as usize + info.RegionSize;
        }
        large::let_go(base..end);
        let entry = self.reservations.remove(&base).unwrap();
        dirty::forget_range(base, entry.end);
        keep_low_again(base);
        Ok(Released::Now)
    }
}

pub fn release(base: usize) -> Result<Released, Refused> {
    transact(|t| t.release(base))
}

/// The addresses below 4 GiB kept for the title, which asks for blocks of hundreds of MiB there. Threads, heaps and
/// libraries of the process would scatter over them first. Reservations of ours, base and bytes, let go for as long as an
/// allocation that has to lie there is made.
static LOW: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());
const LOW_END: usize = 1 << 32;

/// Reserves each free stretch of 64 MiB and more below 4 GiB, as placeholders: parts are cut out of them without the rest
/// ever being free.
fn keep_low(held: &mut Vec<(usize, usize)>) {
    let mut at = SPACE.start;
    while at < LOW_END {
        let Ok(info) = view_region(at) else { break };
        let end = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if end <= at {
            break;
        }
        let from = at.next_multiple_of(ALLOC_GRANULARITY);
        let to = end.min(LOW_END) & !(ALLOC_GRANULARITY - 1);
        if info.State == winapi::MEM_FREE && to >= from + (64 << 20) {
            // Taken by another thread since, it is refused.
            if placeholder(Place::At(from), to - from, ALLOC_GRANULARITY).is_ok() {
                held.push((from, to - from));
            }
        }
        at = end;
    }
    join_kept(held);
}

/// After addresses at `at` were given back.
fn keep_low_again(at: usize) {
    if at < LOW_END {
        let mut held = LOW.lock().unwrap_or_else(|e| e.into_inner());
        if !held.is_empty() {
            keep_low(&mut held);
        }
    }
}

/// Neighbours become one, so that a block of hundreds of MiB finds its place again.
fn join_kept(held: &mut Vec<(usize, usize)>) {
    held.sort_unstable();
    let mut whole: Vec<(usize, usize)> = Vec::with_capacity(held.len());
    for &(at, len) in held.iter() {
        if let Some(last) = whole.last_mut()
            && last.0 + last.1 == at
        {
            let flags = winapi::MEM_RELEASE | winapi::MEM_COALESCE_PLACEHOLDERS;
            // SAFETY: two whole placeholders of ours side by side, which nothing uses.
            if unsafe { winapi::VirtualFree(last.0 as *mut c_void, last.1 + len, flags) } != 0 {
                last.1 += len;
                continue;
            }
        }
        whole.push((at, len));
    }
    *held = whole;
}

/// A placeholder of `len` bytes below 4 GiB in the first of `ranges` with room: a gap too small to be kept, else a part
/// cut out of what is kept. What is kept is never let go whole for it: another thread's allocation landed there in that
/// moment (400 MiB of audio memory), and the card's arenas had no addresses left for the rest of the run.
fn from_kept(ranges: impl Iterator<Item = Place>, len: usize, align: usize) -> Option<usize> {
    let mut held = LOW.lock().unwrap_or_else(|e| e.into_inner());
    if held.is_empty() {
        return None;
    }
    let len = len.next_multiple_of(ALLOC_GRANULARITY);
    let align = align.max(ALLOC_GRANULARITY).next_power_of_two();
    for range in ranges {
        let got = placeholder(range, len, align).ok().or_else(|| {
            let (lowest, highest) = match range {
                Place::Anywhere => (SPACE.start, LOW_END),
                Place::At(at) => (at, at.checked_add(len)?),
                Place::Within { lowest, highest } => (lowest.checked_next_multiple_of(align)?, highest),
            };
            cut(&mut held, lowest, highest, len, align)
        });
        if got.is_some() {
            keep_low(&mut held);
            return got;
        }
    }
    None
}

fn cut(held: &mut Vec<(usize, usize)>, lowest: usize, highest: usize, len: usize, align: usize) -> Option<usize> {
    let (index, at) = held.iter().enumerate().find_map(|(index, &(base, size))| {
        let at = base.max(lowest).checked_next_multiple_of(align)?;
        (at.checked_add(len)? <= (base + size).min(highest)).then_some((index, at))
    })?;
    let (base, size) = held[index];
    if size != len {
        let flags = winapi::MEM_RELEASE | winapi::MEM_PRESERVE_PLACEHOLDER;
        // SAFETY: a part of a placeholder of `keep_low`, which nothing uses: it becomes a placeholder of its own.
        if unsafe { winapi::VirtualFree(at as *mut c_void, len, flags) } == 0 {
            return None;
        }
    }
    held.remove(index);
    if at > base {
        held.push((base, at - base));
    }
    if at + len < base + size {
        held.push((at + len, base + size - at - len));
    }
    held.sort_unstable();
    Some(at)
}

/// Runs `make`, an allocation below 4 GiB, with the addresses kept there let go: the last resort, once no single piece
/// kept has room.
fn in_low<R>(make: impl FnOnce() -> R) -> R {
    let mut held = LOW.lock().unwrap_or_else(|e| e.into_inner());
    if held.is_empty() {
        return make();
    }
    for (at, _) in held.drain(..) {
        // SAFETY: a reservation of `keep_low`, which nothing uses.
        unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) };
    }
    let made = make();
    keep_low(&mut held);
    made
}

/// Where the title's program wants to lie. Its code is patched for this base only, so it cannot start elsewhere.
const IMAGE: Range<usize> = 0x1_4000_0000..0x1_4000_0000 + (512 << 20);
static IMAGE_KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Addresses right below the title's program, kept for hooks. Once the title has loaded, nothing within a jump's reach of
/// its code is free any more: a mod's hook placed then was refused [seen 30 Dec].
const NEAR: Range<usize> = IMAGE.start - (32 << 20)..IMAGE.start;
static NEAR_KEPT: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

fn keep_near() {
    let mut held = NEAR_KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if held.is_empty() && placeholder(Place::At(NEAR.start), NEAR.len(), ALLOC_GRANULARITY).is_ok() {
        held.push((NEAR.start, NEAR.len()));
    }
}

fn from_near(lowest: usize, highest: usize, len: usize, align: usize) -> Option<usize> {
    let mut held = NEAR_KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let align = align.max(ALLOC_GRANULARITY).next_power_of_two();
    cut(&mut held, lowest, highest, len.next_multiple_of(ALLOC_GRANULARITY), align)
}

/// The part of the addresses kept near the title that holds `at`. A mod's own hook library looks for free memory there by
/// itself, and Windows would tell it that all of this is taken.
pub fn kept_near(at: usize) -> Option<Range<usize>> {
    let held = NEAR_KEPT.lock().unwrap_or_else(|e| e.into_inner());
    held.iter().map(|&(base, len)| base..base + len).find(|range| range.contains(&at))
}

/// Lets go of the kept addresses `at..at + len`, for an allocation made right after.
pub fn give_near(at: usize, len: usize) -> bool {
    let from = at & !(ALLOC_GRANULARITY - 1);
    let Some(to) = at.checked_add(len).and_then(|end| end.checked_next_multiple_of(ALLOC_GRANULARITY)) else { return false };
    if len == 0 || from_near(from, to, to - from, ALLOC_GRANULARITY).is_none() {
        return false;
    }
    // SAFETY: the placeholder just cut out, which nothing uses.
    unsafe { winapi::VirtualFree(from as *mut c_void, 0, winapi::MEM_RELEASE) != 0 }
}

/// The title's addresses above the holes, kept while the drivers start: on an RX 6800 something had reserved at least
/// 119 GiB from the first free address here before the title ran, and the title's first 24 GiB found no place [reported
/// 27 Dec; AMD's Direct3D 12 driver is the likely one, not proven]. Who asks for that much now gets it above the title's.
const HIGH: Range<usize> = (8 << 30) + HOLE..SPACE.end;
static HIGH_KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Lets go of the places kept for the title and its program: called right before the program is put there.
pub fn let_go_of_image() {
    if HIGH_KEPT.swap(false, std::sync::atomic::Ordering::AcqRel) {
        // SAFETY: the reservation of `hold`, which nothing uses.
        unsafe { winapi::VirtualFree(HIGH.start as *mut c_void, 0, winapi::MEM_RELEASE) };
    }
    if IMAGE_KEPT.swap(false, std::sync::atomic::Ordering::AcqRel) {
        // SAFETY: the reservation of `hold`, which nothing uses.
        unsafe { winapi::VirtualFree(IMAGE.start as *mut c_void, 0, winapi::MEM_RELEASE) };
    }
}

/// Windows cannot hold the title's whole space and still place views in it; what is short is kept (`LOW`), and the place of
/// the title's program, which the driver's threads and heaps took once [seen 24 Dec, flight `thr2`: the start failed].
pub fn hold(space: Range<usize>) -> Result<(), String> {
    static HOLES: std::sync::Once = std::sync::Once::new();
    HOLES.call_once(|| {
        for hole in CARD_HOLES {
            // SAFETY: a fresh reservation over addresses nothing has, kept for good; refused if somebody has them.
            unsafe { winapi::VirtualAlloc(hole.start as *mut c_void, hole.len(), winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) };
        }
        // SAFETY: as above, let go by `let_go_of_image`.
        let image = unsafe { winapi::VirtualAlloc(IMAGE.start as *mut c_void, IMAGE.len(), winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) };
        IMAGE_KEPT.store(!image.is_null(), std::sync::atomic::Ordering::Release);
        keep_near();
        // (Test: PENGVIN_TEST_BIG_DRIVER=1 reserves 128 GiB as that PC's driver does, =2 also without the range kept.)
        let test = std::env::var_os("PENGVIN_TEST_BIG_DRIVER");
        if test.as_ref().is_none_or(|test| test != "2") {
            // SAFETY: as above, let go by `let_go_of_image`.
            let high = unsafe { winapi::VirtualAlloc(HIGH.start as *mut c_void, HIGH.len(), winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) };
            HIGH_KEPT.store(!high.is_null(), std::sync::atomic::Ordering::Release);
        }
        if test.is_some() {
            // SAFETY: a fresh reservation wherever Windows puts it, kept for good.
            let at = unsafe { winapi::VirtualAlloc(std::ptr::null_mut(), 128 << 30, winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) };
            eprintln!("test: 128 GiB reserved at {at:p}");
        }
    });
    if space.start < LOW_END {
        let mut held = LOW.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_empty() {
            keep_low(&mut held);
        }
    }
    Ok(())
}

pub fn holds() -> Vec<Range<usize>> {
    transact(|t| t.holds())
}

pub fn query(at: usize) -> Option<Info> {
    transact(|t| {
        let (&base, entry) = t.reservations.range(..=at).next_back()?;
        if at >= entry.end {
            return None;
        }
        let (&start, &run) = entry.runs.range(..=at).next_back()?;
        Some(Info {
            reservation: Reservation {
                range: base..entry.end,
                owner: entry.owner,
                shell: entry.shell,
            },
            run: start..run.end,
            state: run.state,
            access: run.access,
            source: run.source,
            method: run.method,
        })
    })
}

pub fn reservation(at: usize) -> Option<Reservation> {
    transact(|t| t.reservation(at))
}

pub fn next_reservation(at: usize) -> Option<usize> {
    transact(|t| t.next_reservation(at))
}

pub fn rows() -> Vec<Row> {
    transact(|t| t.over(0..usize::MAX))
}

pub fn ram() -> Anonymous {
    transact(|t| {
        let mut out = Anonymous::default();
        for entry in t.reservations.values() {
            for (&s, r) in &entry.runs {
                if r.state == State::Committed && r.source == Source::Anonymous {
                    let n = r.end - s;
                    match entry.owner {
                        Owner::Title => out.title += n,
                        Owner::Image => out.image += n,
                        Owner::Ours => out.ours += n,
                    }
                }
            }
        }
        out
    })
}

// A section view must replace one entire placeholder. Keep ownership of
// every split (including the unsplit tail) while constructing the window.
struct WindowSlot {
    at: usize,
    len: usize,
    mapped: bool,
}

impl Drop for WindowSlot {
    fn drop(&mut self) {
        // SAFETY: each slot owns either a whole section view or a placeholder.
        let released = unsafe {
            if self.mapped {
                winapi::UnmapViewOfFile(self.at as *const c_void)
            } else {
                winapi::VirtualFree(self.at as *mut c_void, 0, winapi::MEM_RELEASE)
            }
        };
        if released == 0 {
            tracing::warn!(error = %Refused::kernel(), "cannot release CPU pool window");
        }
    }
}

fn replace_view(fd: crate::BackingHandle, at: usize, offset: u64, len: usize, access: Access) -> Result<(), Refused> {
    let map = winapi::map_view_of_file3().ok_or(Refused::Kernel(127))?;
    let dst = at as *mut c_void;
    // SAFETY: MEM_REPLACE_PLACEHOLDER only accepts an exact placeholder.
    // The section belongs to the pool and remains live during the call.
    let show = |more| unsafe {
        map(fd as winapi::HANDLE, winapi::GetCurrentProcess(), dst, offset, len,
            winapi::MEM_REPLACE_PLACEHOLDER | more, access.bits(), std::ptr::null_mut(), 0)
    };
    // Windows changes no access of a large view later: only memory open from the start is shown so.
    let pages = if access == Access::ReadWrite { large::view(fd, at, offset, len) } else { 0 };
    if pages != 0 {
        // A large view takes no placeholder's place [measured, `win/large.c`]: into the addresses it leaves.
        // SAFETY: the exact placeholder, made by `prepare_view`, under the table's lock; it is put back if this fails.
        let view = lure(|| unsafe {
            winapi::VirtualFree(dst, 0, winapi::MEM_RELEASE);
            map(fd as winapi::HANDLE, winapi::GetCurrentProcess(), dst, offset, len, pages, access.bits(), std::ptr::null_mut(), 0)
        });
        if view == dst {
            large::shown(fd, at, offset, len);
            return Ok(());
        }
        let why = Refused::kernel();
        if !view.is_null() {
            // SAFETY: only the view just returned belongs to this failed operation.
            unsafe { winapi::UnmapViewOfFile(view) };
        }
        // Another thread's memory came to lie there: often for a moment only.
        let began = std::time::Instant::now();
        let mut back = placeholder(Place::At(at), len, ALLOC_GRANULARITY);
        while back.is_err() && began.elapsed().as_millis() < 500 {
            std::thread::yield_now();
            back = placeholder(Place::At(at), len, ALLOC_GRANULARITY);
        }
        tracing::warn!(at = format_args!("{at:#x}"), error = %why, back = back.is_ok(), us = began.elapsed().as_micros() as u64, "large pages: a view is shown by 4 KiB");
        if back.is_err() {
            tell_strangers(at, len);
        }
        back?;
    }
    let view = show(0);
    if view.is_null() {
        return Err(Refused::kernel());
    }
    if view != dst {
        // SAFETY: only the view just returned belongs to this failed operation.
        unsafe { winapi::UnmapViewOfFile(view) };
        return Err(Refused::Shape);
    }
    Ok(())
}

/// Shows the large view that holds `at` in ordinary pages, which can be guarded one by one.
fn small_view(at: usize, open: &[Range<usize>]) -> bool {
    let busy = |view: Range<usize>| open.iter().any(|range| range.start < view.end && view.start < range.end);
    large::to_small(at, busy, |section, at, offset, len| {
        let Some(map) = winapi::map_view_of_file3() else { return false };
        let dst = at as *mut c_void;
        // SAFETY: the whole view, whose place in the table stays; the title's threads that meet the gap wait for it
        // (`large::met_a_gap`).
        let show = |dst| unsafe {
            map(section as winapi::HANDLE, winapi::GetCurrentProcess(), dst, offset, len, 0, winapi::PAGE_READWRITE, std::ptr::null_mut(), 0)
        };
        // Whether the section can still be shown so, before the title's view goes.
        let trial = show(std::ptr::null_mut());
        // SAFETY: the view just made, if any.
        if trial.is_null() || unsafe { winapi::UnmapViewOfFile(trial) } == 0 {
            return false;
        }
        lure(|| {
            // SAFETY: as above.
            if unsafe { winapi::UnmapViewOfFile(dst) } == 0 {
                return false;
            }
            let began = std::time::Instant::now();
            loop {
                // An address without a placeholder takes a view directly.
                if show(dst) == dst {
                    return true;
                }
                if began.elapsed().as_millis() > 500 {
                    tell_strangers(at, len);
                    return false;
                }
                std::thread::yield_now();
            }
        })
    })
}

/// Runs `change`, which leaves addresses of the title's free for a moment. Windows gives a thread that asks for memory
/// the lowest free addresses with room, and in play that was the title's gap [measured, `win/gap.c`]: a stretch of ours at
/// the lowest address is free for as long, and what others ask for meanwhile lies there.
fn lure<R>(change: impl FnOnce() -> R) -> R {
    const BYTES: usize = 1 << 30;
    static KEPT: std::sync::Mutex<Option<Vec<(usize, usize)>>> = std::sync::Mutex::new(None);
    static LEFT: AtomicU64 = AtomicU64::new(0);
    // SAFETY: a fresh reservation, which nothing uses.
    let keep = |at: usize, len: usize| unsafe {
        winapi::VirtualAlloc(at as *mut c_void, len, winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) as usize == at
    };
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let kept = kept.get_or_insert_with(|| {
        match placeholder(Place::Within { lowest: LOW_END, highest: SPACE.end }, BYTES, ALLOC_GRANULARITY) {
            Ok(at) => {
                tracing::info!(at = format_args!("{at:#x}"), "large pages: addresses kept for others' memory");
                vec![(at, BYTES)]
            }
            Err(_) => Vec::new(),
        }
    });
    for &(at, _) in kept.iter() {
        // SAFETY: a reservation of ours that nothing uses.
        unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) };
    }
    let made = change();
    let mut again = Vec::with_capacity(kept.len());
    for &(start, len) in kept.iter() {
        if keep(start, len) {
            again.push((start, len));
            continue;
        }
        // Somebody's memory lies in it now: what is left of it.
        let (mut at, end) = (start, start + len);
        while at < end {
            let Ok(info) = view_region(at) else { break };
            let to = (info.BaseAddress as usize).saturating_add(info.RegionSize).min(end);
            let from = at.next_multiple_of(ALLOC_GRANULARITY);
            if info.State == winapi::MEM_FREE && to > from && keep(from, to - from) {
                again.push((from, to - from));
            }
            if to <= at {
                break;
            }
            at = to;
        }
        let left = again.iter().map(|&(_, len)| len as u64).sum::<u64>() >> 20;
        if LEFT.swap(left >> 6, Ordering::Relaxed) != left >> 6 {
            tracing::info!(left_mb = left, "large pages: others' memory lies in the addresses kept for it");
        }
    }
    *kept = again;
    made
}

fn preserve_view(at: usize) -> Result<(), Refused> {
    let unmap = winapi::unmap_view_of_file2().ok_or(Refused::Kernel(127))?;
    // SAFETY: this is the start of a section view owned by the mapping table.
    if unsafe { unmap(winapi::GetCurrentProcess(), at as *mut c_void, winapi::MEM_PRESERVE_PLACEHOLDER) } == 0 {
        // A large view leaves none by itself.
        // SAFETY: as above.
        if at.is_multiple_of(large::LARGE) && large::any() {
            let bytes = winapi::allocation_of(at).map_or(large::LARGE, |r| r.bytes);
            return large::gone(at, || lure(|| {
                if unsafe { winapi::UnmapViewOfFile(at as *const c_void) } == 0 {
                    return Err(Refused::kernel());
                }
                placeholder(Place::At(at), bytes, ALLOC_GRANULARITY).map(|_| ())
            }));
        }
        return Err(Refused::kernel());
    }
    Ok(())
}

fn preserve_placeholder(at: usize, len: usize) -> Result<(), Refused> {
    // SAFETY: split an owned placeholder or restore the original one
    // over a whole private replacement. Both operations require a size.
    debug_assert_ne!(len, 0);
    let flags = winapi::MEM_RELEASE | winapi::MEM_PRESERVE_PLACEHOLDER;
    if unsafe { winapi::VirtualFree(at as *mut c_void, len, flags) } == 0 {
        return Err(Refused::kernel());
    }
    Ok(())
}

fn join_placeholders(at: usize, len: usize) -> Result<(), Refused> {
    let first = view_region(at)?;
    if first.AllocationBase as usize != at || first.RegionSize > len {
        return Err(Refused::Shape);
    }
    if first.RegionSize < len {
        let flags = winapi::MEM_RELEASE | winapi::MEM_COALESCE_PLACEHOLDERS;
        // SAFETY: the table owns this entire span and all its views are gone.
        if unsafe { winapi::VirtualFree(at as *mut c_void, len, flags) } == 0 {
            return Err(Refused::kernel());
        }
    }
    Ok(())
}

/// Makes `[at, at + len)` one placeholder again. Views taken away in several parts leave one placeholder each, and
/// a larger view fits in none of them.
fn gather_placeholders(at: usize, len: usize) -> Result<(), Refused> {
    let end = at.checked_add(len).ok_or(Refused::Asked)?;
    let mut from = at;
    while from < end {
        let info = view_region(from)?;
        if info.State != winapi::MEM_RESERVE || info.RegionSize == 0 {
            return Err(Refused::Taken);
        }
        let stop = (from + info.RegionSize).min(end);
        // Only the first and the last may reach past the range: the part inside is split off.
        if info.AllocationBase as usize != from || from + info.RegionSize != stop {
            preserve_placeholder(from, stop - from)?;
        }
        from = stop;
    }
    join_placeholders(at, len)
}

fn pool_window(pages: &Pages) -> Result<Vec<WindowSlot>, Refused> {
    if !pages.window || pages.bytes == 0 {
        return Ok(Vec::new());
    }
    if !pages.grain.is_multiple_of(ALLOC_GRANULARITY) {
        return Err(Refused::Shape);
    }
    let reserve = winapi::virtual_alloc2().ok_or(Refused::Kernel(127))?;
    let span = pages.bytes.checked_next_multiple_of(ALLOC_GRANULARITY).ok_or(Refused::Asked)?;
    let mut slots = Vec::with_capacity(pages.offsets.len());
    // SAFETY: a fresh, inaccessible reservation for the host window. It does
    // not need to occupy the low address range reserved for the title.
    let base = unsafe {
        reserve(winapi::GetCurrentProcess(), std::ptr::null_mut(), span,
            winapi::MEM_RESERVE | winapi::MEM_RESERVE_PLACEHOLDER, winapi::PAGE_NOACCESS,
            std::ptr::null_mut(), 0)
    };
    if base.is_null() {
        return Err(Refused::kernel());
    }
    slots.push(WindowSlot { at: base as usize, len: span, mapped: false });
    for (i, &offset) in pages.offsets.iter().enumerate() {
        let at = slots[i].at;
        let rest = slots[i].len;
        if rest > pages.grain {
            preserve_placeholder(at, pages.grain)?;
            slots[i].len = pages.grain;
            slots.push(WindowSlot { at: at + pages.grain, len: rest - pages.grain, mapped: false });
        }
        if let Some(off) = offset {
            replace_view(pages.fd, at, off, slots[i].len, Access::ReadWrite)?;
            slots[i].mapped = true;
        }
    }
    Ok(slots)
}

pub fn store(pages: Pages) -> Result<Store, Refused> {
    if pages.grain == 0 || pages.bytes.div_ceil(pages.grain) != pages.offsets.len() {
        return Err(Refused::Shape);
    }
    let window = pool_window(&pages)?;
    let n = pages.offsets.len();
    let s = transact(|t| {
        t.next_store += 1;
        let id = t.next_store;
        t.stores.insert(
            id,
            Stored {
                placed: None,
                pages,
                window,
                shown: vec![0; n],
            },
        );
        Store(id)
    });
    STORE_GENERATION.fetch_add(1, Ordering::Release);
    Ok(s)
}

/// A store of one page, the whole of `memory`, which its driver maps where it is shown.
pub fn store_placed(memory: std::sync::Arc<dyn Placed>) -> Store {
    let bytes = memory.bytes();
    let pages = Pages { kind: Kind::Card, fd: 0, ours: false, bytes, grain: bytes, offsets: vec![Some(0)], whole: true, window: false, homed: false };
    let store = transact(|t| {
        t.next_store += 1;
        t.stores.insert(t.next_store, Stored { placed: Some(memory), pages, window: Vec::new(), shown: vec![0] });
        Store(t.next_store)
    });
    STORE_GENERATION.fetch_add(1, Ordering::Release);
    store
}

/// Addresses reserved while a driver maps, so that it finds room only where it is wanted.
struct Held(Vec<usize>);

impl Drop for Held {
    fn drop(&mut self) {
        for &at in &self.0 {
            // SAFETY: a reservation of `hold_others`, which nothing uses.
            unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) };
        }
    }
}

const USER_END: usize = 0x7fff_ffff_0000;

/// Reserves each free stretch that has room for `len` bytes. Just less than `len` is left at the end of each, for what
/// other threads allocate meanwhile: our own allocator takes 32 MiB at a multiple of 32 MiB, which half of 64 MiB does
/// not have, so that it took the title's address instead. The stretch that ends at `hole` leaves it at its start, or
/// nothing where it is small: what was left at its end and the hole made one stretch, whose start the driver took.
///
/// `VirtualQuery` goes through the pages of what it is asked about, which took up to a third of a second in the middle of
/// play; an allocation is passed in one step, and only free stretches are asked for that way. `ours` are the title's
/// reservations, `(start, end)` in order, which are made of many allocations and hold nothing free: one step each.
fn hold_others(hole: usize, len: usize, ours: &[(usize, usize)]) -> Held {
    static BY_PAGES: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("PENGVIN_WALK_ALL").is_some());
    let spare = (len - 1) & !(ALLOC_GRANULARITY - 1);
    let mut free = Vec::with_capacity(256);
    let mut at = ALLOC_GRANULARITY;
    while at < USER_END {
        if !*BY_PAGES
            && let Some(&(start, end)) = ours.get(ours.partition_point(|&(_, end)| end <= at))
            && start <= at
        {
            at = end;
            continue;
        }
        if !*BY_PAGES
            && let Some(region) = winapi::allocation_of(at)
            && let end = region.base.saturating_add(region.bytes)
            && end > at
        {
            at = end;
            continue;
        }
        let Ok(info) = view_region(at) else { break };
        let end = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if end <= at {
            break;
        }
        let (from, to) = (at.next_multiple_of(ALLOC_GRANULARITY), end.min(USER_END) & !(ALLOC_GRANULARITY - 1));
        if info.State == winapi::MEM_FREE && to == hole && to > from {
            let left = if to >= from + len { spare } else { 0 };
            free.push((from + left, to - from - left));
        } else if info.State == winapi::MEM_FREE && to >= from + len {
            free.push((from, to - from - spare));
        }
        at = end;
    }
    let mut held = Held(Vec::with_capacity(free.len()));
    for (from, bytes) in free {
        // SAFETY: a fresh reservation; refused where another thread was faster.
        let got = unsafe { winapi::VirtualAlloc(from as *mut c_void, bytes, winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) };
        if got as usize == from {
            held.0.push(from);
        }
    }
    held
}

/// Runs `make` while a hole of `len` bytes at `at` is the only free stretch with room for so much, and
/// says whether the hole could be had. For the driver check: where a driver puts what it makes.
pub fn steered<R>(at: usize, len: usize, make: impl FnOnce() -> R) -> (R, bool) {
    // SAFETY: a fresh reservation, let go again below.
    let hole = unsafe { winapi::VirtualAlloc(at as *mut c_void, len, winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) } as usize;
    let held = hold_others(at, len, &[]);
    if hole != 0 {
        // SAFETY: reserved just now, and nothing uses it.
        unsafe { winapi::VirtualFree(hole as *mut c_void, 0, winapi::MEM_RELEASE) };
    }
    let made = make();
    drop(held);
    (made, hole == at)
}

/// Whether nothing is at `at`.
pub fn is_free(at: usize) -> bool {
    view_region(at).is_ok_and(|info| info.State == winapi::MEM_FREE)
}

/// (Test) `PENGVIN_TEST_STRANGER=<n>`: the n-th address let go is taken by memory of nobody's, as another thread's was.
fn stranger(at: usize, len: usize) {
    static LEFT: std::sync::LazyLock<std::sync::atomic::AtomicUsize> = std::sync::LazyLock::new(|| {
        std::sync::atomic::AtomicUsize::new(std::env::var("PENGVIN_TEST_STRANGER").ok().and_then(|n| n.parse().ok()).unwrap_or(0))
    });
    let left = LEFT.load(Ordering::Relaxed);
    if left != 0 && len >= 16 << 20 {
        LEFT.store(left - 1, Ordering::Relaxed);
        if left == 1 {
            // SAFETY: a fresh allocation, kept.
            // As a new thread's stack lies: from the start on.
            unsafe { winapi::VirtualAlloc(at as *mut c_void, 2 << 20, winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) };
        }
    }
}

/// Has a driver make memory it maps at `at`, inside a reservation where nothing is shown. AMD's driver chooses the
/// address when the memory is made, not when it is mapped, so `make` does both, and returns where it landed; it
/// is asked again while it lands elsewhere, since a driver hands out memory it kept from an earlier one first.
/// What landed elsewhere is returned beside it, for the caller to free.
///
/// The way to choose the address is Darner's (`rebar_pool.rs`): every other stretch with room is held.
pub fn make_placed<M>(at: usize, len: usize, mut make: impl FnMut() -> Option<(usize, M)>) -> (Result<M, Refused>, Vec<M>) {
    const TRIES: usize = 6;
    let mut elsewhere = Vec::new();
    let made = transact(|t| {
        let end = at.checked_add(len).ok_or(Refused::Asked)?;
        let entry = t.reservations.range(..=at).next_back().map(|(_, entry)| entry).ok_or(Refused::NotReserved)?;
        if end > entry.end || !entry.uses_placeholder {
            let there: Vec<_> = t.reservations.range(..end).rev().take_while(|(_, entry)| entry.end > at).map(|(&base, entry)| format!("{base:#x}-{:#x}{}", entry.end, if entry.uses_placeholder { "" } else { " plain" })).collect();
            let told = |(&base, entry): (&usize, &ResEntry)| format!("{base:#x}-{:#x}{}", entry.end, if entry.uses_placeholder { "" } else { " plain" });
            let below: Vec<_> = t.reservations.range(..end).rev().take(4).map(told).collect();
            let above: Vec<_> = t.reservations.range(end..).take(2).map(told).collect();
            tracing::warn!(at = format_args!("{at:#x}"), len, ?there, ?below, ?above, "the reservations where card memory is wanted");
            return Err(Refused::Shape);
        }
        let first = entry.runs.range(..=at).next_back().map_or(at, |(&k, _)| k);
        if entry.runs.range(first..end).any(|(_, run)| run.end > at && (run.state != State::Reserved || run.source.shown())) {
            return Err(Refused::Taken);
        }
        if t.lent_in(at, len).next().is_some() {
            return Err(Refused::Taken);
        }
        prepare_view(at, len)?;
        let started = std::time::Instant::now();
        let ours: Vec<_> = t.reservations.iter().map(|(&base, entry)| (base, entry.end)).collect();
        let held = hold_others(at, len, &ours);
        let walked = started.elapsed();
        // Until this is over other threads wait for memory of theirs: one that came between had the title's address.
        let gap = crate::gap::Gap::open();
        // SAFETY: the table's own placeholder, which shows nothing.
        if unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) } == 0 {
            return Err(Refused::kernel());
        }
        stranger(at, len);
        for _ in 0..TRIES {
            match make() {
                Some((landed, memory)) if landed == at => {
                    tracing::info!(at = format_args!("{at:#x}"), mb = len >> 20, held = held.0.len(), elsewhere = elsewhere.len(), walk_us = walked.as_micros() as u64, all_us = started.elapsed().as_micros() as u64, others_waited = ?crate::gap::waits(), "card memory mapped at the title's address");
                    t.lent.insert(at, len);
                    LENT.store(t.lent.len(), Ordering::Release);
                    // Given back while the others still wait: let go first, their calls ran into a row of ours.
                    drop(held);
                    drop(gap);
                    return Ok(memory);
                }
                Some((_, memory)) => {
                    elsewhere.push(memory);
                }
                None => break,
            }
        }
        // Without the placeholder the title would write into nothing. Another thread, or the driver for three seconds,
        // may have something small there: the others are let go first, so that it is asked for with room elsewhere.
        let held_count = held.0.len();
        drop(held);
        let start = std::time::Instant::now();
        let back = loop {
            let back = placeholder(Place::At(at), len, ALLOC_GRANULARITY);
            // Plain memory of another thread stays; the driver's own (write-combined) goes within three seconds.
            if back.is_ok() || start.elapsed().as_secs() >= 5 || strangers(at, len).any(|info| info.Protect == winapi::PAGE_READWRITE) {
                break back;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        tracing::warn!(ms = start.elapsed().as_millis() as u64, at = format_args!("{at:#x}"), mb = len >> 20, tries = elsewhere.len(), held = held_count, kept = back.is_ok(),
            "the driver does not map card memory at the title's address; the pool is copied to the card");
        if back.is_err() {
            tell_strangers(at, len);
            // What is still free there is held: the driver's next memory would come to lie across it and the neighbour.
            let gaps: Vec<_> = regions(at, len).filter(|info| info.State == winapi::MEM_FREE).collect();
            for gap in gaps {
                let from = (gap.BaseAddress as usize).max(at).next_multiple_of(ALLOC_GRANULARITY);
                let to = (gap.BaseAddress as usize + gap.RegionSize).min(end) & !(ALLOC_GRANULARITY - 1);
                if to > from {
                    // SAFETY: a fresh reservation of free addresses, never used and never given back.
                    unsafe { winapi::VirtualAlloc(from as *mut c_void, to - from, winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) };
                }
            }
            LOST.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(at..end);
        }
        back?;
        Err(Refused::NoRoom)
    });
    (made, elsewhere)
}

/// Where somebody else's memory lies in what the title had reserved: it took the address between our letting go of it
/// and the driver's mapping, and nothing can be shown there any more.
static LOST: std::sync::Mutex<Vec<Range<usize>>> = std::sync::Mutex::new(Vec::new());

/// Whether a part of the range is lost to somebody else's memory (see [`LOST`]).
pub fn is_lost(at: usize, len: usize) -> bool {
    LOST.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|lost| lost.start < at + len && at < lost.end)
}

/// The regions Windows sees in a range, in order.
fn regions(at: usize, len: usize) -> impl Iterator<Item = winapi::MEMORY_BASIC_INFORMATION> {
    let mut now = at;
    std::iter::from_fn(move || {
        let info = (now < at + len).then(|| view_region(now).ok()).flatten()?;
        let end = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        (end > now).then(|| now = end)?;
        Some(info)
    })
}

fn strangers(at: usize, len: usize) -> impl Iterator<Item = winapi::MEMORY_BASIC_INFORMATION> {
    regions(at, len).filter(|info| info.State != winapi::MEM_FREE)
}

/// Says what lies in a range that should be empty: a line for each allocation.
fn tell_strangers(at: usize, len: usize) {
    let mut last = 0;
    for info in strangers(at, len) {
        let from = info.AllocationBase as usize;
        if std::mem::replace(&mut last, from) != from {
            tracing::error!(at = format_args!("{:#x}", info.BaseAddress as usize), kb = info.RegionSize >> 10, from = format_args!("{from:#x}"),
                state = format_args!("{:#x}", info.State), kind = format_args!("{:#x}", info.Type), protect = format_args!("{:#x}", info.Protect),
                "somebody else's memory lies at an address of the title's");
        }
    }
}

/// How many stretches [`Table::lent`] has.
static LENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Frees card memory kept where the title is shown nothing any more, in a range it wants for something else.
static LET_GO: std::sync::OnceLock<fn(Range<usize>)> = std::sync::OnceLock::new();

pub fn on_lent_wanted(let_go: fn(Range<usize>)) {
    let _ = LET_GO.set(let_go);
}

/// Whether a driver's memory is at `at` without being shown to the title, in a reservation that still stands.
pub fn is_lent(at: usize) -> bool {
    LENT.load(Ordering::Acquire) != 0 && transact(|t| t.lent.contains_key(&at))
}

/// Whether a driver's memory lies somewhere in the range, not shown.
pub fn any_lent(at: usize, len: usize) -> bool {
    LENT.load(Ordering::Acquire) != 0 && transact(|t| t.lent_in(at, len).next().is_some())
}

/// Tries to have a placeholder again where a driver's freed memory was. False while the driver still has the address.
pub fn lent_back(at: usize) -> bool {
    transact(|t| {
        let Some(&len) = t.lent.get(&at) else { return true };
        let back = placeholder(Place::At(at), len, ALLOC_GRANULARITY).is_ok();
        if back {
            t.lent.remove(&at);
            LENT.store(t.lent.len(), Ordering::Release);
        }
        back
    })
}

/// The range is wanted for memory of another kind: what a driver has there goes. AMD's keeps the address of freed
/// memory under 256 MiB for three seconds.
fn clear_lent(at: usize, len: usize) {
    if !any_lent(at, len) {
        return;
    }
    let start = std::time::Instant::now();
    if let Some(let_go) = LET_GO.get() {
        let_go(at..at + len);
    }
    loop {
        let left: Vec<usize> = transact(|t| t.lent_in(at, len).collect());
        let kept = left.into_iter().filter(|&at| !lent_back(at)).count();
        let waited = start.elapsed();
        if kept == 0 || waited.as_secs() >= 5 {
            tracing::warn!(at = format_args!("{at:#x}"), mb = len >> 20, kept, ms = waited.as_millis() as u64,
                "the title wanted an address where card memory had been");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

pub fn close(store: Store) -> Result<(), Refused> {
    let removed = transact(|t| {
        if let Some(s) = t.stores.get(&store.0)
            && s.shown.iter().any(|&c| c > 0)
        {
            return Err(Refused::Stores);
        }
        Ok(t.stores.remove(&store.0))
    })?;
    drop(removed);
    STORE_GENERATION.fetch_add(1, Ordering::Release);
    Ok(())
}

pub fn window(store: Store) -> Option<usize> {
    transact(|t| t.stores.get(&store.0)?.window.first().map(|slot| slot.at))
}

pub fn showing(store: Store, offset: u64, len: usize) -> Result<Vec<Range<usize>>, Refused> {
    let end = offset.saturating_add(len as u64);
    transact(|t| {
        if !t.stores.contains_key(&store.0) {
            return Err(Refused::Gone);
        }
        let mut out = Vec::new();
        for entry in t.reservations.values() {
            for (&run_start, run) in &entry.runs {
                if let Source::Store {
                    store: s,
                    offset: run_off,
                } = run.source
                    && s == store
                {
                    let run_len = (run.end - run_start) as u64;
                    let run_end = run_off.saturating_add(run_len);
                    let lo = run_off.max(offset);
                    let hi = run_end.min(end);
                    if lo < hi {
                        let va_lo = run_start + (lo - run_off) as usize;
                        let va_hi = run_start + (hi - run_off) as usize;
                        out.push(va_lo..va_hi);
                    }
                }
            }
        }
        Ok(out)
    })
}

pub fn shown_bytes(store: Store) -> usize {
    transact(|t| {
        t.stores
            .get(&store.0)
            .map_or(0, |s| s.shown.iter().sum())
    })
}

/// Whether the store has the page now, given with it or by [`page_back`].
pub fn has_page(store: Store, page: usize) -> bool {
    transact(|t| t.stores.get(&store.0).is_some_and(|s| s.pages.offsets.get(page).is_some_and(Option::is_some)))
}

/// Pages held off from being written while the driver moves them. Only NVK moves pages that way, so there are none here.
#[must_use]
pub struct Moving(std::convert::Infallible);

pub fn hold_writes<Kept>(_patience: std::time::Duration, _find: impl Fn() -> Option<(Vec<(Store, u64)>, Kept)>) -> Option<Moving> {
    None
}

impl Moving {
    pub fn show(self, _offset_of: impl FnMut(usize) -> Option<u64>) {
        match self.0 {}
    }
}

pub fn page_back(store: Store, page: usize, offset: u64) -> Result<(), Refused> {
    transact(|t| {
        let Some(s) = t.stores.get_mut(&store.0) else {
            return Err(Refused::Gone);
        };
        if page >= s.pages.offsets.len() {
            return Err(Refused::Asked);
        }
        if let Some(slot) = s.window.get_mut(page) {
            if slot.mapped {
                return if s.pages.offsets[page] == Some(offset) { Ok(()) } else { Err(Refused::Taken) };
            }
            replace_view(s.pages.fd, slot.at, offset, slot.len, Access::ReadWrite)?;
            slot.mapped = true;
        }
        s.pages.offsets[page] = Some(offset);
        Ok(())
    })
}

pub fn page_gone(store: Store, page: usize) -> Result<(), Refused> {
    transact(|t| {
        let Some(s) = t.stores.get_mut(&store.0) else {
            return Err(Refused::Gone);
        };
        if page >= s.pages.offsets.len() {
            return Err(Refused::Asked);
        }
        if s.shown[page] != 0 {
            return Err(Refused::Stores);
        }
        if let Some(slot) = s.window.get_mut(page) && slot.mapped {
            preserve_view(slot.at)?;
            slot.mapped = false;
        }
        s.pages.offsets[page] = None;
        Ok(())
    })
}

pub fn map(at: usize, len: usize, store: Store, offset: u64, access: Access) -> Result<(), Refused> {
    map_inner(at, len, store, offset, access, true)
}

pub fn map_unpublished(
    at: usize,
    len: usize,
    store: Store,
    offset: u64,
    access: Access,
) -> Result<(), Refused> {
    map_inner(at, len, store, offset, access, false)
}

fn view_region(at: usize) -> Result<winapi::MEMORY_BASIC_INFORMATION, Refused> {
    let mut info = winapi::MEMORY_BASIC_INFORMATION::default();
    // SAFETY: VirtualQuery inspects the address without dereferencing it.
    if unsafe { winapi::VirtualQuery(at as *const c_void, &mut info, size_of::<winapi::MEMORY_BASIC_INFORMATION>()) } == 0 {
        return Err(Refused::kernel());
    }
    Ok(info)
}

// Restoring a private replacement requires its exact allocation size.
// A remaining placeholder needs a split only for a subrange.
fn prepare_view(at: usize, len: usize) -> Result<(), Refused> {
    let mut info = view_region(at)?;
    if info.RegionSize < len {
        if info.State != winapi::MEM_RESERVE {
            return Err(Refused::Shape);
        }
        gather_placeholders(at, len)?;
        info = view_region(at)?;
        if info.RegionSize < len {
            return Err(Refused::Shape);
        }
    }
    let exact = info.AllocationBase as usize == at && info.RegionSize == len;
    match info.State {
        winapi::MEM_RESERVE if exact => Ok(()),
        winapi::MEM_RESERVE => preserve_placeholder(at, len),
        winapi::MEM_COMMIT if exact && info.Type == winapi::MEM_PRIVATE
            && view_region(at + len)?.AllocationBase != info.AllocationBase => preserve_placeholder(at, len),
        _ => Err(Refused::Taken),
    }
}

fn map_inner(
    at: usize,
    len: usize,
    store: Store,
    offset: u64,
    access: Access,
    published: bool,
) -> Result<(), Refused> {
    if len == 0 || at % ALLOC_GRANULARITY != 0 || len % ALLOC_GRANULARITY != 0 {
        return Err(Refused::Asked);
    }
    let end = at.checked_add(len).ok_or(Refused::Asked)?;
    if any_lent(at, len) && !transact(|t| t.stores.get(&store.0).is_some_and(|s| s.placed.is_some())) {
        clear_lent(at, len);
    }
    transact(|t| {
        let Some((&base, entry)) = t.reservations.range(..=at).next_back() else {
            return Err(Refused::NotReserved);
        };
        if end > entry.end {
            return Err(Refused::NotReserved);
        }
        let Some(s) = t.stores.get_mut(&store.0) else {
            return Err(Refused::Gone);
        };
        if !entry.uses_placeholder || offset.checked_add(len as u64).is_none_or(|n| n > s.pages.bytes as u64) {
            return Err(Refused::Shape);
        }
        if let Some(memory) = &s.placed {
            if offset != 0 || len != s.pages.bytes || s.shown[0] != 0 {
                return Err(Refused::Shape);
            }
            if memory.home() != at || t.lent.remove(&at).is_none() {
                return Err(Refused::Shape);
            }
            LENT.store(t.lent.len(), Ordering::Release);
            memory.landed();
            s.shown[0] = len;
            let source = Source::Store { store, offset };
            t.set_run(base, at, end, Run { end, state: State::Committed, access, source, method: dirty::Method::Faults, published });
            t.store_changed(at..end);
            return Ok(());
        }
        let mut views = Vec::new();
        let mut done = 0;
        while done < len {
            let from = offset as usize + done;
            let (page, within) = (from / s.pages.grain, from % s.pages.grain);
            let n = (s.pages.grain - within).min(len - done);
            let off = s.pages.offsets[page].ok_or(Refused::Gone)?;
            let file_offset = off.checked_add(within as u64).ok_or(Refused::Asked)?;
            views.push((at + done, page, file_offset, n));
            done += n;
        }
        let fresh = at == base && entry.runs.len() == 1 && entry.runs[&base].state == State::Reserved;
        for (i, &(dst, _, off, n)) in views.iter().enumerate() {
            if let Err(why) = prepare_view(dst, n)
                .and_then(|()| replace_view(s.pages.fd, dst, off, n, access))
            {
                for &(made, ..) in &views[..i] {
                    preserve_view(made)?;
                }
                if fresh {
                    // Allow one private commit over the original span on fallback.
                    join_placeholders(base, entry.end - base)?;
                }
                return Err(why);
            }
        }
        for &(_, page, _, n) in &views {
            s.shown[page] += n;
        }
        t.set_run(
            base,
            at,
            end,
            Run {
                end,
                state: State::Committed,
                access,
                source: Source::Store { store, offset },
                method: dirty::Method::Faults,
                published,
            },
        );
        t.store_changed(at..end);
        Ok(())
    })
}

pub fn publish(at: usize, len: usize) -> Result<(), Refused> {
    let end = at.checked_add(len).ok_or(Refused::Asked)?;
    transact(|t| {
        if let Some((&base, entry)) = t.reservations.range(..=at).next_back()
            && end <= entry.end
            && let Some((_, &run)) = entry.runs.range(..=at).next_back()
        {
            t.set_run(base, at, end, Run { published: true, ..run });
        }
        Ok(())
    })
}

pub fn unmap(at: usize, len: usize) -> Result<(), Refused> {
    let end = at.checked_add(len).ok_or(Refused::Asked)?;
    transact(|t| {
        let Some((&base, entry)) = t.reservations.range(..=at).next_back() else {
            return Err(Refused::NotReserved);
        };
        if end > entry.end {
            return Err(Refused::NotReserved);
        }
        // One logical range may span multiple section views. Validate all
        // boundaries before touching any of them, then account for each one.
        let mut views = Vec::new();
        let first = entry.runs.range(..=at).next_back().map_or(at, |(&k, _)| k);
        for (&start, run) in entry.runs.range(first..end) {
            let Source::Store { store, offset } = run.source else { continue };
            if run.end <= at {
                continue;
            }
            let s = t.stores.get(&store.0).ok_or(Refused::Gone)?;
            let mut dst = at.max(start);
            let stop = end.min(run.end);
            if s.placed.is_some() {
                if dst != start || stop != run.end {
                    return Err(Refused::Shape);
                }
                views.push((dst, stop - dst, store, 0));
                continue;
            }
            while dst < stop {
                let info = view_region(dst)?;
                if info.Type != winapi::MEM_MAPPED || info.AllocationBase as usize != dst {
                    return Err(Refused::Shape);
                }
                // The write watch changes protection per page. VirtualQuery
                // splits a single section view at each protection change.
                let from = offset as usize + (dst - start);
                let limit = (stop - dst).min(s.pages.grain - from % s.pages.grain);
                let mut n = info.RegionSize;
                loop {
                    if n == 0 || n > limit {
                        return Err(Refused::Shape);
                    }
                    let next = view_region(dst + n)?;
                    if next.AllocationBase != info.AllocationBase {
                        break;
                    }
                    if next.RegionSize == 0 || next.Type != winapi::MEM_MAPPED {
                        return Err(Refused::Shape);
                    }
                    n = n.checked_add(next.RegionSize).ok_or(Refused::Shape)?;
                }
                views.push((dst, n, store, from / s.pages.grain));
                dst += n;
            }
        }
        // Include the unused alignment tail of a fresh graphics allocation.
        // Future fallback commits or remaps can then cover the entire span.
        let padded = base == at && entry.end > end
            && entry.runs.get(&end).is_some_and(|r| r.end == entry.end && r.state == State::Reserved);
        let lent = views.iter().any(|&(_, _, store, _)| t.stores.get(&store.0).is_some_and(|s| s.placed.is_some()));
        let coalesce = !lent && (views.len() > 1 || padded) && views.iter().map(|v| v.1).sum::<usize>() == len;
        let span = if padded { entry.end - at } else { len };
        for (dst, n, store, page) in views {
            let s = t.stores.get_mut(&store.0).ok_or(Refused::Gone)?;
            let shown = s.shown.get_mut(page).ok_or(Refused::Shape)?;
            let remaining = shown.checked_sub(n).ok_or(Refused::Shape)?;
            if let Some(memory) = &s.placed {
                memory.hidden();
                t.lent.insert(dst, n);
                LENT.store(t.lent.len(), Ordering::Release);
            } else {
                preserve_view(dst)?;
            }
            *shown = remaining;
            t.set_run(base, dst, dst + n, Run {
                end: dst + n,
                state: State::Reserved,
                access: Access::None,
                source: Source::Nothing,
                method: dirty::Method::Faults,
                published: true,
            });
        }
        if coalesce && let Err(error) = join_placeholders(at, span) {
            tracing::warn!(%error, "cannot coalesce unmapped section views");
        }
        t.store_changed(at..end);
        Ok(())
    })
}

pub struct Pin {
    ranges: Vec<Range<usize>>,
}

impl Drop for Pin {
    fn drop(&mut self) {
        transact(|t| {
            for r in &self.ranges {
                if let Some(c) = t.pins.get_mut(&r.start) {
                    *c = c.saturating_sub(1);
                    if *c == 0 {
                        t.pins.remove(&r.start);
                    }
                }
            }
        });
    }
}

pub struct Claim {
    _ranges: Vec<Range<usize>>,
}

pub fn pin(at: usize, len: usize, _access: Access) -> Result<Pin, Refused> {
    let end = at.checked_add(len).ok_or(Refused::Asked)?;
    transact(|t| {
        *t.pins.entry(at).or_insert(0) += 1;
    });
    Ok(Pin {
        ranges: vec![at..end],
    })
}

pub fn claim(ranges: &[Range<usize>]) -> Claim {
    Claim {
        _ranges: ranges.to_vec(),
    }
}

// ============================================================================
// read, own, host
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unmapped {
    pub at: usize,
    pub len: usize,
}

impl fmt::Display for Unmapped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unmapped memory at {:#x} ({} bytes)", self.at, self.len)
    }
}

impl std::error::Error for Unmapped {}

pub fn read(at: usize, out: &mut [u8]) -> Result<(), Unmapped> {
    if crate::fault::read(at, out) {
        Ok(())
    } else {
        Err(Unmapped { at, len: out.len() })
    }
}

pub fn read_slots32(at: usize, offsets: &[u32], out: &mut [u8]) -> Result<(), Unmapped> {
    if crate::fault::read_slots32(at, offsets, out) {
        Ok(())
    } else {
        Err(Unmapped { at, len: out.len() })
    }
}

pub fn read_rows32(at: &[u64], out: &mut [[u8; 32]]) -> bool {
    crate::fault::read_rows32(at, out)
}

pub fn read_words(at: usize, out: &mut [u64]) -> Result<(), Unmapped> {
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(out.as_mut_ptr().cast::<u8>(), size_of_val(out))
    };
    read(at, bytes)
}

pub(crate) fn title(at: usize, len: usize) -> bool {
    let Some(end) = at.checked_add(len) else {
        return false;
    };
    at >= SPACE.start && end <= SPACE.end
}

pub fn readable(at: usize, len: usize) -> bool {
    let Some(end) = at.checked_add(len) else { return false };
    let mut cursor = at;
    while cursor < end {
        let Ok(info) = view_region(cursor) else { return false };
        if info.State != winapi::MEM_COMMIT || info.Protect & (winapi::PAGE_NOACCESS | winapi::PAGE_GUARD) != 0 {
            return false;
        }
        let next = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if next <= cursor {
            return false;
        }
        cursor = next;
    }
    true
}

pub fn shown(at: usize, len: usize) -> bool {
    let Some(end) = at.checked_add(len) else {
        return false;
    };
    transact(|t| {
        let over = t.over(at..end);
        !over.is_empty() && over.iter().all(|r| r.source.shown())
    })
}

pub fn shown_runs() -> Vec<Range<usize>> {
    transact(|t| {
        let mut out = Vec::new();
        for entry in t.reservations.values() {
            for (&s, r) in &entry.runs {
                if r.source.shown() && r.published {
                    out.push(s..r.end);
                }
            }
        }
        out
    })
}

pub fn shown_any(at: usize, len: usize) -> bool {
    let Some(end) = at.checked_add(len) else {
        return false;
    };
    transact(|t| t.over(at..end).iter().any(|r| r.source.shown()))
}

pub fn copy_from(at: usize, into: &mut [u8]) -> usize {
    if let Ok(n) = crate::sys::read_own(at, into) {
        return n;
    }
    if crate::fault::read(at, into) {
        into.len()
    } else {
        0
    }
}

/// # Safety
/// Destination bytes must not alias live Rust references.
pub unsafe fn copy_to(at: usize, bytes: &[u8]) -> usize {
    if unsafe { crate::fault::write(at, bytes) } {
        bytes.len()
    } else {
        0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRun {
    pub image: Range<usize>,
    pub run: Range<usize>,
    pub access: Access,
}

pub fn host_run(at: usize) -> Option<HostRun> {
    let mut mbi = winapi::MEMORY_BASIC_INFORMATION::default();
    // SAFETY: valid out-pointer.
    if unsafe {
        winapi::VirtualQuery(
            at as *const c_void,
            &mut mbi,
            size_of::<winapi::MEMORY_BASIC_INFORMATION>(),
        )
    } == 0
    {
        return None;
    }
    if mbi.State != winapi::MEM_COMMIT || mbi.Type != winapi::MEM_IMAGE {
        return None;
    }
    let start = at & !(PAGE - 1);
    let end = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
    let img_base = mbi.AllocationBase as usize;
    Some(HostRun {
        image: img_base..end,
        run: start..end,
        access: Access::from_win(mbi.Protect),
    })
}

pub fn next_host_segment(at: usize) -> Option<usize> {
    let mut cur = at;
    for _ in 0..4096 {
        let mut mbi = winapi::MEMORY_BASIC_INFORMATION::default();
        if unsafe {
            winapi::VirtualQuery(
                cur as *const c_void,
                &mut mbi,
                size_of::<winapi::MEMORY_BASIC_INFORMATION>(),
            )
        } == 0
        {
            return None;
        }
        if mbi.State == winapi::MEM_COMMIT && mbi.Type == winapi::MEM_IMAGE {
            return Some(mbi.BaseAddress as usize);
        }
        let next = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
        if next <= cur {
            return None;
        }
        cur = next;
    }
    None
}

pub fn protect_host(at: usize, len: usize, access: Access) -> Result<Access, Refused> {
    protect(at, len, access)
}

#[path = "mem/far_windows.rs"]
pub mod far;
#[path = "mem/large_windows.rs"]
pub mod large;

// ============================================================================
// Hybrid dirty-page tracker (VEH PAGE_READONLY atomic bitmap)
// ============================================================================

pub mod dirty {
    use super::*;

    /// A watch of one's own range, which Linux does with userfaultfd. Not ported: none is ever
    /// made, so what would keep results between calls works them out each time.
    #[derive(Debug)]
    pub struct Own(std::convert::Infallible);

    impl Own {
        pub fn new(_at: usize, _len: usize) -> Option<Self> {
            None
        }

        pub fn drain(&self, _pages: &mut Vec<usize>) -> bool {
            match self.0 {}
        }
    }
    use crate::fault::{self, Order};
    use crate::winapi::{CONTEXT, EXCEPTION_ACCESS_VIOLATION, EXCEPTION_RECORD};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Faults {
        Afforded,
        NotAfforded,
        Every,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Method {
        Kernel,
        Faults,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Refusal {
        Asked,
        NotWatched,
        Kernel(i32),
        Router(String),
        NotAfforded { at: usize },
        Watched(Faults),
    }

    impl fmt::Display for Refusal {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Refusal::Asked => write!(f, "not a range of whole pages in one reservation"),
                Refusal::NotWatched => write!(f, "no watched reservation holds the range"),
                Refusal::Kernel(e) => write!(f, "{}", io::Error::from_raw_os_error(*e)),
                Refusal::Router(s) => write!(f, "the fault router: {s}"),
                Refusal::NotAfforded { at } => write!(f, "{at:#x} requires write-fault watching"),
                Refusal::Watched(w) => write!(f, "already watched as {w:?}"),
            }
        }
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Written {
        pub pages: Vec<usize>,
        pub stopped: usize,
        pub blind: usize,
        /// Ranges a drain skipped: they show other pages since the CPU view was read.
        pub remapped: Vec<Range<usize>>,
    }

    #[derive(Debug)]
    pub enum DrainItem {
        Ok(Written),
        Fallback,
    }

    struct WatchRegion {
        base: usize,
        end: usize,
        write_watch: bool,
        bitmap: Vec<AtomicU64>,
        // One bit per bitmap word. A zero summary skips 16 MiB of clean
        // mappings without touching any of their page bits.
        pending: Vec<AtomicU64>,
        // Only committed, logically read-write pages may be opened by the VEH.
        writable: Vec<AtomicU64>,
    }

    impl WatchRegion {
        fn mark(&self, word: usize, bits: u64) {
            if bits != 0 {
                self.bitmap[word].fetch_or(bits, Ordering::Release);
                self.pending[word / 64].fetch_or(1 << (word % 64), Ordering::Release);
            }
        }

        fn take(&self, word: usize, mask: u64) -> u64 {
            // Remove the hint first. A concurrent VEH marks the bits before
            // publishing its hint, so it can leave a redundant hint but never
            // a dirty page without one. Keep bits outside a partial drain.
            let summary = &self.pending[word / 64];
            let bit = 1 << (word % 64);
            summary.fetch_and(!bit, Ordering::AcqRel);
            let was = self.bitmap[word].fetch_and(!mask, Ordering::AcqRel);
            if was & !mask != 0 {
                summary.fetch_or(bit, Ordering::Release);
            }
            was & mask
        }

        fn next_word(&self, mut word: usize, end: usize) -> Option<usize> {
            while word < end {
                let index = word / 64;
                let set = self.pending[index].load(Ordering::Acquire) & (!0u64 << (word % 64));
                if set != 0 {
                    let next = index * 64 + set.trailing_zeros() as usize;
                    return (next < end).then_some(next);
                }
                word = (index + 1) * 64;
            }
            None
        }

        fn changed(&self, start: usize, end: usize, run: Run) {
            let lo = (start - self.base) / PAGE;
            let hi = (end - self.base) / PAGE;
            for word in lo / 64..hi.div_ceil(64) {
                let first = lo.saturating_sub(word * 64);
                let last = (hi - word * 64).min(64);
                let mask = (!0u64 << first) & (!0u64 >> (64 - last));
                if run.state == State::Committed && run.access == Access::ReadWrite {
                    self.writable[word].fetch_or(mask, Ordering::Release);
                    // The first drain must include writes made before the watch
                    // was installed, including a new view at an old address.
                    self.mark(word, mask);
                } else {
                    self.writable[word].fetch_and(!mask, Ordering::Release);
                    if run.state != State::Committed {
                        self.take(word, mask);
                    }
                }
            }
        }

        // New mappings can be gigabytes long. Group their consecutive
        // writable pages, splitting at actual Win32 view boundaries instead
        // of issuing one VirtualProtect for every 64 KiB of a large view.
        fn rearm(&self, pages: &[usize]) -> Result<(), Refusal> {
            if pages.is_empty() {
                return Ok(());
            }
            // A kernel write into a read-only buffer fails without raising
            // a user-mode fault. While an I/O guard is live, keep reporting
            // overlapping pages until a drain can see the completed write.
            let open = OPEN_RANGES.lock().unwrap_or_else(|e| e.into_inner());
            let can_arm = |page: usize| {
                let index = (page - self.base) / PAGE;
                let bit = 1 << (index % 64);
                if self.writable[index / 64].load(Ordering::Acquire) & bit == 0 {
                    return false;
                }
                if open.iter().any(|range| range.contains(&page)) {
                    self.mark(index / 64, bit);
                    return false;
                }
                true
            };
            let mut i = 0;
            while i < pages.len() {
                let mut at = pages[i];
                i += 1;
                if !can_arm(at) {
                    continue;
                }
                let mut end = at + PAGE;
                while i < pages.len() && pages[i] == end && can_arm(end) {
                    end += PAGE;
                    i += 1;
                }
                while at < end {
                    let mut stop = end;
                    if at / ALLOC_GRANULARITY != (end - 1) / ALLOC_GRANULARITY {
                        let info = view_region(at).map_err(|_| Refusal::NotWatched)?;
                        stop = end.min(info.BaseAddress as usize + info.RegionSize);
                        if stop <= at || info.State != winapi::MEM_COMMIT {
                            return Err(Refusal::NotWatched);
                        }
                    }
                    let mut old = 0;
                    // SAFETY: contiguous committed writable pages in one view.
                    let mut guard = || unsafe { winapi::VirtualProtect(at as *mut c_void, stop - at, winapi::PAGE_READONLY, &mut old) } != 0;
                    if !guard() && !(super::large::any() && super::small_view(at, &open) && guard()) {
                        return Err(Refusal::Kernel(io::Error::last_os_error().raw_os_error().unwrap_or(0)));
                    }
                    at = stop;
                }
            }
            Ok(())
        }

        // Section views can be adjacent but VirtualProtect may not span two
        // views. A 64 KiB allocation-granularity block lies within one view.
        fn protect_bits(&self, word: usize, mut bits: u64, protection: u32) -> Result<(), Refusal> {
            bits &= self.writable[word].load(Ordering::Acquire);
            if bits != 0 && protection == winapi::PAGE_READONLY {
                // ResetWriteWatch must honour the same I/O guards as a feed drain.
                let mut pages = [0usize; 64];
                let count = bits.count_ones() as usize;
                for page in &mut pages[..count] {
                    *page = self.base + (word * 64 + bits.trailing_zeros() as usize) * PAGE;
                    bits &= bits - 1;
                }
                return self.rearm(&pages[..count]);
            }
            while bits != 0 {
                let bit = bits.trailing_zeros() as usize;
                let at = self.base + (word * 64 + bit) * PAGE;
                let left = (ALLOC_GRANULARITY - at % ALLOC_GRANULARITY) / PAGE;
                let count = ((bits >> bit).trailing_ones() as usize).min(left);
                let mut old = 0;
                // SAFETY: only the committed writable pages in this view.
                if unsafe { winapi::VirtualProtect(at as *mut c_void, count * PAGE, protection, &mut old) } == 0 {
                    return Err(Refusal::Kernel(io::Error::last_os_error().raw_os_error().unwrap_or(0)));
                }
                bits &= !(((1u64 << count) - 1) << bit);
            }
            Ok(())
        }
    }

    pub(super) fn changed(base: usize, start: usize, end: usize, run: Run) {
        let g = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(reg) = g.iter().find(|reg| reg.base == base) {
            reg.changed(start, end, run);
        }
    }

    static WATCHES: Mutex<Vec<std::sync::Arc<WatchRegion>>> = Mutex::new(Vec::new());
    /// Keeps removed regions alive so lock-free VEH readers of `FAST_SLOTS` never dereference freed memory.
    static RETIRED: Mutex<Vec<std::sync::Arc<WatchRegion>>> = Mutex::new(Vec::new());
    static WATCH_COUNT: AtomicU64 = AtomicU64::new(0);
    static FAULTS_TAKEN: AtomicU64 = AtomicU64::new(0);
    static INSTALLED: OnceLock<Result<(), String>> = OnceLock::new();
    static UNPROTECTED: AtomicBool = AtomicBool::new(false);

    // Only scan slots that have been used. Each graphics pool can own a watch.
    const MAX_FAST: usize = 4096;
    static USED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static FAST_SLOTS: [std::sync::atomic::AtomicUsize; MAX_FAST] =
        [const { std::sync::atomic::AtomicUsize::new(0) }; MAX_FAST];

    unsafe fn on_write_fault(code: u32, record: &EXCEPTION_RECORD, _ctx: &mut CONTEXT) -> bool {
        if code != EXCEPTION_ACCESS_VIOLATION
            || record.NumberParameters < 2
            || record.ExceptionInformation[0] != 1
        {
            return false;
        }
        let addr = record.ExceptionInformation[1];
        let page = addr & !(PAGE - 1);
        for slot in &FAST_SLOTS[..USED.load(Ordering::Acquire)] {
            let ptr = slot.load(Ordering::Acquire);
            if ptr == 0 {
                continue;
            }
            // SAFETY: region stays pinned in `WATCHES` or `RETIRED` for process lifetime.
            let reg = unsafe { &*(ptr as *const WatchRegion) };
            if !reg.write_watch && page >= reg.base && page < reg.end {
                let idx = (page - reg.base) / PAGE;
                let bit = 1u64 << (idx % 64);
                if reg.writable[idx / 64].load(Ordering::Acquire) & bit == 0 {
                    return false;
                }
                let mut old = 0u32;
                // SAFETY: the page was writable before we armed the watch.
                if unsafe { winapi::VirtualProtect(page as *mut c_void, PAGE, winapi::PAGE_READWRITE, &mut old) } == 0 {
                    return false;
                }
                reg.mark(idx / 64, bit);
                FAULTS_TAKEN.fetch_add(1, Ordering::Relaxed);
                if let Some(who) = &*COUNTED {
                    let at = _ctx.Rip as usize;
                    let first = at.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 52;
                    for i in 0..16 {
                        let (key, count) = &who[(first + i) % who.len()];
                        let had = key.load(Ordering::Relaxed);
                        if had == at || had == 0 && key.compare_exchange(0, at, Ordering::Relaxed, Ordering::Relaxed).is_ok_and(|_| true) {
                            count.fetch_add(1, Ordering::Relaxed);
                            break;
                        }
                    }
                }
                return true;
            }
        }
        false
    }

    /// (Test) `PENGVIN_TEST_WRITE_FAULTS=1`: how many first writes each place in the code makes.
    static COUNTED: std::sync::LazyLock<Option<Vec<(std::sync::atomic::AtomicUsize, AtomicU64)>>> = std::sync::LazyLock::new(|| {
        std::env::var_os("PENGVIN_TEST_WRITE_FAULTS").map(|_| (0..4096).map(|_| Default::default()).collect())
    });

    /// The places counted since the last call, most first.
    pub fn counted() -> Option<Vec<(usize, u64)>> {
        let who = COUNTED.as_ref()?;
        let mut found: Vec<_> = who.iter()
            .map(|(at, count)| (at.load(Ordering::Relaxed), count.swap(0, Ordering::Relaxed)))
            .filter(|&(_, n)| n != 0)
            .collect();
        found.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        Some(found)
    }

    fn ensure_installed() -> Result<(), String> {
        INSTALLED
            .get_or_init(|| { let _ = &*COUNTED; fault::register(Order::Dirty, &[EXCEPTION_ACCESS_VIOLATION], on_write_fault) })
            .clone()
    }

    pub fn forget_range(base: usize, end: usize) {
        let mut g = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
        for slot in &FAST_SLOTS[..USED.load(Ordering::Acquire)] {
            let ptr = slot.load(Ordering::Acquire);
            if ptr != 0 {
                // SAFETY: region is pinned in `WATCHES`/`RETIRED`.
                let reg = unsafe { &*(ptr as *const WatchRegion) };
                if reg.base == base && reg.end == end {
                    slot.store(0, Ordering::Release);
                }
            }
        }
        let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
        let mut i = 0;
        while i < g.len() {
            if g[i].base == base && g[i].end == end {
                retired.push(g.remove(i));
                WATCH_COUNT.fetch_add(1, Ordering::Release);
            } else {
                i += 1;
            }
        }
    }

    pub fn watch(base: usize, faults: Faults) -> Result<(), Refusal> {
        transact(|t| {
            let entry = t.reservations.get_mut(&base).ok_or(Refusal::NotWatched)?;
            if let Some(existing) = entry.watched {
                return if existing == faults { Ok(()) } else { Err(Refusal::Watched(existing)) };
            }
            let write_watch = entry.write_watch;
            if !write_watch {
                ensure_installed().map_err(Refusal::Router)?;
            }
            let mut g = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
            let words = if write_watch { 0 } else { (entry.end - base).div_ceil(PAGE * 64) };
            let reg = std::sync::Arc::new(WatchRegion {
                base,
                end: entry.end,
                write_watch,
                bitmap: (0..words).map(|_| AtomicU64::new(0)).collect(),
                pending: (0..words.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
                writable: (0..words).map(|_| AtomicU64::new(0)).collect(),
            });
            if !write_watch {
                let slot = FAST_SLOTS.iter().position(|s| s.load(Ordering::Acquire) == 0)
                    .ok_or(Refusal::NotAfforded { at: base })?;
                for (&start, &run) in &entry.runs {
                    if run.state == State::Committed {
                        reg.changed(start, run.end, run);
                    }
                }
                FAST_SLOTS[slot].store(std::sync::Arc::as_ptr(&reg) as usize, Ordering::Release);
                USED.fetch_max(slot + 1, Ordering::Release);
            }
            // The feed consumes pages in ascending VA order even if the
            // reservations were watched or recycled in a different order.
            let pos = g.partition_point(|r| r.base < base);
            g.insert(pos, reg);
            entry.watched = Some(faults);
            WATCH_COUNT.fetch_add(1, Ordering::Release);
            Ok(())
        })
    }

    pub fn method(at: usize) -> Option<Method> {
        let info = query(at)?;
        (info.state == State::Committed).then_some(info.method)
    }

    pub fn drain_many(
        requests: &[(usize, usize, u64)],
        accept: impl Fn(usize, u64) -> bool,
    ) -> Vec<DrainItem> {
        if requests.is_empty() {
            return Vec::new();
        }
        // Validate the entire run before consuming any bits. The feed uses
        // Fallback to install new watches and to leave title-owned ones alone.
        transact(|table| requests.iter().map(|&(at, end, stores)| {
            if at >= end || at % PAGE != 0 || end % PAGE != 0 {
                return DrainItem::Fallback;
            }
            let mut cur = at;
            while cur < end {
                let Some((&base, entry)) = table.reservations.range(..=cur).next_back() else {
                    return DrainItem::Fallback;
                };
                if entry.end <= cur || entry.watched != Some(Faults::Every) || !accept(base, entry.shell) {
                    return DrainItem::Fallback;
                }
                cur = entry.end;
            }
            match drain_held(table, at, end - at, stores) {
                Ok(found) => DrainItem::Ok(found),
                Err(_) => DrainItem::Fallback,
            }
        }).collect())
    }

    pub fn written(at: usize, len: usize, do_reset: bool, max: usize) -> Result<Written, Refusal> {
        if len == 0 {
            return Err(Refusal::Asked);
        }
        let start = at & !(PAGE - 1);
        let end = at.saturating_add(len).next_multiple_of(PAGE);
        let g = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Written::default();
        let mut covered = 0;
        let first = g.partition_point(|r| r.end <= start);
        for reg in g[first..].iter().take_while(|r| r.base < end) {
            let r_start = start.max(reg.base);
            let r_end = end.min(reg.end);
            covered += r_end - r_start;
            if reg.write_watch {
                let mut cur = r_start;
                let flags = if do_reset {
                    winapi::WRITE_WATCH_FLAG_RESET
                } else {
                    0
                };
                let mut addrs = [std::ptr::null_mut(); 512];
                while cur < r_end {
                    let rem_pages = (r_end - cur) / PAGE;
                    let want = if max != 0 {
                        let left = max.saturating_sub(out.pages.len());
                        if left == 0 {
                            out.stopped = cur;
                            return Ok(out);
                        }
                        left.min(addrs.len()).min(rem_pages)
                    } else {
                        addrs.len().min(rem_pages)
                    };
                    let mut count = want;
                    let mut gran = 0u32;
                    // SAFETY: queries kernel hardware PTE dirty bits with zero page faults.
                    let rc = unsafe {
                        winapi::GetWriteWatch(
                            flags,
                            cur as *mut c_void,
                            rem_pages * PAGE,
                            addrs.as_mut_ptr(),
                            &mut count,
                            &mut gran,
                        )
                    };
                    if rc != 0 {
                        return Err(Refusal::Kernel(rc as i32));
                    }
                    if count == 0 {
                        break;
                    }
                    let mut last_va = cur;
                    for &ptr in &addrs[..count] {
                        let va = ptr as usize;
                        out.pages.push(va);
                        if va >= last_va {
                            last_va = va;
                        }
                    }
                    if count < want {
                        break;
                    }
                    cur = last_va.saturating_add(PAGE);
                }
                continue;
            }

            let first_page = out.pages.len();
            let lo = (r_start - reg.base) / PAGE;
            let hi = (r_end - reg.base) / PAGE;
            let mut next = lo / 64;
            while let Some(w_idx) = reg.next_word(next, hi.div_ceil(64)) {
                let first_bit = lo.saturating_sub(w_idx * 64);
                let last_bit = (hi - w_idx * 64).min(64);
                let mask = (!0u64 << first_bit) & (!0u64 >> (64 - last_bit));
                let mut bits = if do_reset {
                    reg.take(w_idx, mask)
                } else {
                    reg.bitmap[w_idx].load(Ordering::Acquire) & mask
                };
                while bits != 0 && (max == 0 || out.pages.len() < max) {
                    let bit = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    out.pages.push(reg.base + (w_idx * 64 + bit) * PAGE);
                }
                if bits != 0 {
                    if do_reset {
                        reg.mark(w_idx, bits);
                    }
                    out.stopped = reg.base + (w_idx * 64 + bits.trailing_zeros() as usize) * PAGE;
                    break;
                }
                next = w_idx + 1;
            }
            if do_reset && let Err(why) = reg.rearm(&out.pages[first_page..]) {
                for &page in &out.pages[first_page..] {
                    let index = (page - reg.base) / PAGE;
                    reg.mark(index / 64, 1 << (index % 64));
                }
                return Err(why);
            }
            if out.stopped != 0 {
                return Ok(out);
            }
        }
        if covered != end - start {
            return Err(Refusal::NotWatched);
        }
        Ok(out)
    }

    /// Drains the written pages. `stores` is the store generation from before the CPU views were
    /// read: what was mapped since keeps its writes for the next walk.
    pub fn drain(at: usize, len: usize, stores: u64) -> Result<(Written, bool), Refusal> {
        transact(|table| drain_held(table, at, len, stores)).map(|found| (found, true))
    }

    fn drain_held(table: &Table, at: usize, len: usize, stores: u64) -> Result<Written, Refusal> {
        let remapped = table.changed_since(&(at..at + len), stores);
        if remapped.is_empty() {
            return written(at, len, true, 0);
        }
        let mut found = Written::default();
        let mut from = at;
        for part in remapped.iter().chain([&(at + len..at + len)]) {
            if from < part.start {
                match written(from, part.start - from, true, 0) {
                    Ok(some) => found.pages.extend(some.pages),
                    Err(why) => {
                        // What was taken already is told again with the whole range.
                        if found.pages.is_empty() {
                            return Err(why);
                        }
                        found.remapped.push(from..part.start);
                    }
                }
            }
            from = part.end;
        }
        found.remapped.extend(remapped);
        found.remapped.sort_unstable_by_key(|part| part.start);
        Ok(found)
    }

    pub fn maybe_written(at: usize, len: usize) -> bool {
        // Called for every cached view before every submission. Do not
        // allocate a page list or reset bits merely to decide whether to drain.
        let Some(end) = at.checked_add(len) else { return true };
        let g = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
        let mut cursor = at;
        for reg in &g[g.partition_point(|r| r.end <= at)..] {
            if cursor >= end {
                break;
            }
            if reg.base > cursor || reg.write_watch {
                return true;
            }
            let lo = (cursor - reg.base) / PAGE;
            cursor = reg.end.min(end);
            let hi = (cursor - reg.base).div_ceil(PAGE);
            let mut next = lo / 64;
            while let Some(word) = reg.next_word(next, hi.div_ceil(64)) {
                let first = lo.saturating_sub(word * 64);
                let last = (hi - word * 64).min(64);
                let mask = (!0u64 << first) & (!0u64 >> (64 - last));
                if reg.bitmap[word].load(Ordering::Acquire) & mask != 0 {
                    return true;
                }
                next = word + 1;
            }
        }
        cursor != end
    }

    pub fn watches() -> u64 {
        WATCH_COUNT.load(Ordering::Acquire)
    }

    pub fn faults_taken() -> u64 {
        FAULTS_TAKEN.load(Ordering::Relaxed)
    }

    pub fn reset(at: usize, len: usize) -> Result<(), Refusal> {
        let start = at & !(PAGE - 1);
        let end = at.saturating_add(len).next_multiple_of(PAGE);
        let g = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
        for reg in g.iter() {
            if reg.end <= start || reg.base >= end {
                continue;
            }
            let r_start = start.max(reg.base);
            let r_end = end.min(reg.end);
            if reg.write_watch {
                // SAFETY: resets hardware dirty tracking bits without changing page protections.
                unsafe {
                    winapi::ResetWriteWatch(r_start as *mut c_void, r_end - r_start);
                }
                continue;
            }
            let lo = (r_start - reg.base) / PAGE;
            let hi = (r_end - reg.base) / PAGE;
            let mut w_idx = lo / 64;
            let w_end = hi.div_ceil(64);
            while w_idx < w_end {
                let first_bit = if w_idx == lo / 64 { lo % 64 } else { 0 };
                let last_bit = if w_idx + 1 == w_end {
                    let rem = hi % 64;
                    if rem == 0 { 64 } else { rem }
                } else {
                    64
                };
                let mask = (!0u64 << first_bit)
                    & if last_bit == 64 {
                        !0u64
                    } else {
                        (1u64 << last_bit) - 1
                    };
                let pending = reg.take(w_idx, mask);
                if let Err(why) = reg.protect_bits(w_idx, pending, winapi::PAGE_READONLY) {
                    reg.mark(w_idx, pending);
                    return Err(why);
                }
                w_idx += 1;
            }
        }
        Ok(())
    }

    // Order: WATCHES, then OPEN_RANGES. Do not hold either across I/O.
    // Track each writer separately, even when two buffers share a page or
    // a watch is installed only after the system call has started.
    static OPEN_RANGES: Mutex<Vec<Range<usize>>> = Mutex::new(Vec::new());

    #[must_use = "hold the guard until the system call has finished writing"]
    pub struct Opened(Option<Range<usize>>);

    impl Drop for Opened {
        fn drop(&mut self) {
            let Some(range) = &self.0 else { return };
            let mut open = OPEN_RANGES.lock().unwrap_or_else(|e| e.into_inner());
            let pos = open.iter().position(|r| r == range).expect("registered I/O buffer");
            open.swap_remove(pos);
        }
    }

    pub fn open(at: usize, len: usize) -> Opened {
        let start = at & !(PAGE - 1);
        let Some(end) = at.checked_add(len).and_then(|n| n.checked_next_multiple_of(PAGE)) else {
            return Opened(None);
        };
        if len == 0 {
            return Opened(None);
        }
        let g = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
        OPEN_RANGES.lock().unwrap_or_else(|e| e.into_inner()).push(start..end);
        let guard = Opened(Some(start..end));
        let first = g.partition_point(|r| r.end <= start);
        for reg in g[first..].iter().take_while(|r| r.base < end) {
            if reg.write_watch {
                continue;
            }
            let lo = (start.max(reg.base) - reg.base) / PAGE;
            let hi = (end.min(reg.end) - reg.base) / PAGE;
            let mut w_idx = lo / 64;
            let w_end = hi.div_ceil(64);
            while w_idx < w_end {
                let first_bit = if w_idx == lo / 64 { lo % 64 } else { 0 };
                let last_bit = if w_idx + 1 == w_end {
                    let rem = hi % 64;
                    if rem == 0 { 64 } else { rem }
                } else {
                    64
                };
                let mask = (!0u64 << first_bit)
                    & if last_bit == 64 {
                        !0u64
                    } else {
                        (1u64 << last_bit) - 1
                    };
                let mask = mask & reg.writable[w_idx].load(Ordering::Acquire);
                let _ = reg.protect_bits(w_idx, mask, winapi::PAGE_READWRITE);
                reg.mark(w_idx, mask);
                w_idx += 1;
            }
        }
        guard
    }

    /// Opens pages about to be filled at one call instead of one exception for each. They count as
    /// written from now; a drain before the write arms them again and costs only that exception.
    pub fn open_ahead(at: usize, len: usize) {
        static OFF: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("PENGVIN_TEST_NO_OPEN_AHEAD").is_some());
        let start = at & !(PAGE - 1);
        let Some(end) = at.checked_add(len) else { return };
        if len == 0 || *OFF {
            return;
        }
        for slot in &FAST_SLOTS[..USED.load(Ordering::Acquire)] {
            let ptr = slot.load(Ordering::Acquire);
            if ptr == 0 {
                continue;
            }
            // SAFETY: region stays pinned in `WATCHES` or `RETIRED` for process lifetime.
            let reg = unsafe { &*(ptr as *const WatchRegion) };
            if reg.write_watch || start >= reg.end || end <= reg.base {
                continue;
            }
            let lo = (start.max(reg.base) - reg.base) / PAGE;
            let hi = (end.min(reg.end) - reg.base).div_ceil(PAGE);
            for word in lo / 64..hi.div_ceil(64) {
                let first = lo.saturating_sub(word * 64);
                let last = (hi - word * 64).min(64);
                let mask = (!0u64 << first) & (!0u64 >> (64 - last))
                    & reg.writable[word].load(Ordering::Acquire)
                    & !reg.bitmap[word].load(Ordering::Acquire);
                // As in `on_write_fault`: open first, then mark, so a drain never misses a page that is open.
                if mask != 0 && reg.protect_bits(word, mask, winapi::PAGE_READWRITE).is_ok() {
                    reg.mark(word, mask);
                }
            }
        }
    }

    // Table::set_run already marks the new view in the mapping transaction.
    pub fn remapped(_at: usize, _len: usize) {}

    pub fn unprotected() -> bool {
        UNPROTECTED.load(Ordering::Relaxed)
    }

    pub fn unprotected_why() -> Option<&'static str> {
        None
    }
}

/// What lies in `range` and how much of it is free in one piece, for a refusal's log line: pieces of 16 MiB and more.
pub fn taken(range: Range<usize>) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let (mut at, mut free) = (range.start, 0);
    while at < range.end {
        let Ok(info) = view_region(at) else { break };
        let end = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if end <= at {
            break;
        }
        let len = end.min(range.end) - at;
        if info.State == winapi::MEM_FREE {
            free = free.max(len);
        } else if len >= 16 << 20 {
            let _ = write!(out, " {at:#x}+{:#x} (allocation {:#x}, state {:#x}, type {:#x})", len, info.AllocationBase as usize, info.State, info.Type);
        }
        at = end;
    }
    format!("longest free {free:#x}; taken:{out}")
}

/// How far this program is from a limit set on its group of processes: Windows sets none.
pub fn before_limit() -> Option<u64> {
    None
}

/// The title never gets more RAM for a card that shares it here, so there is nothing to give back.
pub fn lower_limit(_bytes: u64) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod low_tests {
    use super::*;

    /// Threads that ask for memory anywhere while parts below 4 GiB are handed out never land between them.
    #[test]
    fn what_is_kept_below_4_gib_is_never_let_go() {
        hold(SPACE).unwrap();
        let kept = || LOW.lock().unwrap().iter().map(|&(_, len)| len).sum::<usize>();
        let before = kept();
        assert!(before > 512 << 20, "{before:#x} kept");
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let asked = scope.spawn(|| {
                let mut low = 0;
                while !stop.load(Ordering::Relaxed) {
                    let at = placeholder(Place::Within { lowest: CARD_START, highest: SPACE.end }, 128 << 20, 0).unwrap();
                    low += usize::from(at < LOW_END);
                    // SAFETY: the placeholder just made.
                    unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) };
                }
                low
            });
            let place = Place::Within { lowest: CARD_START, highest: 0xE000_0000 };
            let mut got = Vec::new();
            for _ in 0..64 {
                got.push(alloc_placeholder(place, 4 << 20, 2 << 20).unwrap());
            }
            for (index, &at) in got.iter().enumerate() {
                assert!((CARD_START..0xE000_0000).contains(&at) && at.is_multiple_of(2 << 20));
                assert!(got[..index].iter().all(|&other| at.abs_diff(other) >= 4 << 20));
            }
            for at in got {
                let mut held = LOW.lock().unwrap();
                held.push((at, 4 << 20));
                join_kept(&mut held);
            }
            stop.store(true, Ordering::Relaxed);
            assert_eq!(asked.join().unwrap(), 0, "an allocation of another thread landed in what is kept");
        });
        assert_eq!(kept(), before, "what was given back is whole again");
        let at = alloc_placeholder(Place::Within { lowest: CARD_START, highest: 0xE000_0000 }, 256 << 20, 2 << 20).unwrap();
        // SAFETY: as above.
        unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) };
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;

    #[test]
    fn the_page_file_grows_to_its_set_size_or_the_drives() {
        const G: u64 = 1 << 30;
        assert_eq!(page_file_size("C:\\pagefile.sys 4096 8192", 32 * G, 1000 * G, 500 * G), 8 * G);
        assert_eq!(page_file_size("?:\\pagefile.sys", 32 * G, 1000 * G, 500 * G), 96 * G);
        assert_eq!(page_file_size("C:\\pagefile.sys 0 0", 32 * G, 400 * G, 60 * G), 30 * G);
        let [ram, commit, grows] = room();
        println!("free RAM {} MiB, commit {} MiB, page file grows by {} MiB", ram >> 20, commit >> 20, grows >> 20);
        assert!(ram != 0 && commit != 0);
    }

    #[test]
    fn allocations_are_passed_in_one_step() {
        const LEN: usize = 1 << 30;
        // SAFETY: a reservation of our own, let go at the end.
        let at = unsafe { winapi::VirtualAlloc(std::ptr::null_mut(), 2 * LEN, winapi::MEM_RESERVE, winapi::PAGE_NOACCESS) } as usize;
        assert!(at != 0);
        // SAFETY: inside it.
        let some = unsafe { winapi::VirtualAlloc((at + 0x10000) as *mut c_void, LEN, winapi::MEM_COMMIT, winapi::PAGE_READWRITE) } as usize;
        assert_eq!(some, at + 0x10000);
        for page in (0..LEN).step_by(4096) {
            // SAFETY: committed just now.
            unsafe { ((some + page) as *mut u8).write_volatile(1) };
        }
        let region = winapi::allocation_of(some + 0x5000).expect("an allocation");
        assert_eq!((region.base, region.bytes), (at, 2 * LEN));
        let time = |what: &str, ask: &dyn Fn(usize) -> Option<usize>| {
            let (started, mut from, mut steps) = (std::time::Instant::now(), ALLOC_GRANULARITY, 0);
            while from < USER_END {
                match ask(from).filter(|&end| end > from) {
                    Some(end) => from = end,
                    None => break,
                }
                steps += 1;
            }
            println!("{what}: {steps} steps, {:?}", started.elapsed());
            from
        };
        let free = |at: usize| view_region(at).ok().map(|info| info.BaseAddress as usize + info.RegionSize);
        let (pages, whole) = (time("by pages", &free), time("whole", &|at| winapi::allocation_of(at).map(|r| r.base + r.bytes).or_else(|| free(at))));
        assert!(pages >= USER_END && whole >= USER_END);
        // SAFETY: the reservation above.
        unsafe { winapi::VirtualFree(at as *mut c_void, 0, winapi::MEM_RELEASE) };
    }

    #[test]
    fn a_block_taken_away_in_parts_is_shown_whole_again() {
        const BLOCK: usize = 2 << 20;
        const PIECE: usize = ALLOC_GRANULARITY;
        // SAFETY: a section of the page file, kept until the test ends.
        let fd = unsafe {
            winapi::CreateFileMappingW(winapi::INVALID_HANDLE_VALUE, std::ptr::null_mut(), winapi::PAGE_READWRITE, 0, (2 * BLOCK) as u32, std::ptr::null())
        };
        assert!(!fd.is_null());
        let store = store(Pages {
            kind: Kind::Ram,
            fd: fd as _,
            ours: false,
            bytes: 2 * BLOCK,
            grain: BLOCK,
            offsets: vec![Some(0), Some(BLOCK as u64)],
            whole: true,
            window: false,
            homed: false,
        })
        .unwrap();
        let base = reserve(Place::Anywhere, 4 * BLOCK, BLOCK, Owner::Ours).unwrap();
        let at = base + BLOCK;
        let show = |at, len, offset| map(at, len, store, offset, Access::ReadWrite);
        // Shown in three parts, one of them two views, and taken away part by part.
        for _ in 0..3 {
            show(at, PIECE, 0).unwrap();
            show(at + PIECE, PIECE, PIECE as u64).unwrap();
            show(at + 8 * PIECE, 3 * PIECE, 8 * PIECE as u64).unwrap();
            unmap(at + 8 * PIECE, 3 * PIECE).unwrap();
            unmap(at, 2 * PIECE).unwrap();
            show(at, BLOCK, 0).unwrap();
            unmap(at, BLOCK).unwrap();
            // A range that ends inside the next placeholder, and one over two blocks.
            show(at + PIECE, PIECE, 0).unwrap();
            unmap(at + PIECE, PIECE).unwrap();
            show(at, 5 * PIECE, 0).unwrap();
            // SAFETY: shown just now.
            unsafe { std::ptr::write_bytes(at as *mut u8, 7, 5 * PIECE) };
            assert!(show(at + PIECE, BLOCK - PIECE, 0).is_err(), "something is shown there");
            unmap(at, 5 * PIECE).unwrap();
            show(at, 2 * BLOCK, 0).unwrap();
            // SAFETY: shown just now.
            assert_eq!(unsafe { *(at as *const u8) }, 7);
            unmap(at, 2 * BLOCK).unwrap();
            // Plain memory there in between, whole and with a hole.
            commit(at, BLOCK, Access::ReadWrite).unwrap();
            decommit_for_views(at, BLOCK).unwrap();
            show(at, BLOCK, 0).unwrap();
            unmap(at, BLOCK).unwrap();
            // Plain memory after views in parts, and after plain memory in parts.
            show(at, PIECE, 0).unwrap();
            show(at + PIECE, 3 * PIECE, PIECE as u64).unwrap();
            unmap(at, PIECE).unwrap();
            unmap(at + PIECE, 3 * PIECE).unwrap();
            commit(at, BLOCK, Access::ReadWrite).unwrap();
            // SAFETY: committed just now.
            unsafe { std::ptr::write_bytes(at as *mut u8, 9, BLOCK) };
            decommit_for_views(at, BLOCK).unwrap();
            commit(at + PIECE, PIECE, Access::ReadWrite).unwrap();
            decommit(at + PIECE, PIECE).unwrap();
            commit(at, BLOCK, Access::ReadWrite).unwrap();
            // SAFETY: committed just now.
            assert_eq!(unsafe { *((at + BLOCK - 1) as *const u8) }, 0);
            decommit_for_views(at, BLOCK).unwrap();
            show(at, BLOCK, 0).unwrap();
            unmap(at, BLOCK).unwrap();
            commit(at, 2 * PIECE, Access::ReadWrite).unwrap();
            decommit_for_views(at, 2 * PIECE).unwrap();
            decommit_for_views(at, BLOCK).unwrap();
            show(at, BLOCK, 0).unwrap();
            unmap(at, BLOCK).unwrap();
        }
    }
}

/// The RAM in the form of Linux's `/proc/meminfo`, for the readers both systems share.
pub fn info_text() -> String {
    format!("MemTotal: {} kB\nMemAvailable: {} kB\n", total() >> 10, available() >> 10)
}

/// Nouveau's own bound on Linux; no driver has one here.
pub fn ttm_ram_limit() -> u64 {
    total() as u64 / 2
}
