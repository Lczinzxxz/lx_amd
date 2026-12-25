//! The console's DirectStorage (`XCRDAPI.dll`): a factory that opens files
//! and creates request queues and status arrays the title polls. Its
//! interfaces have grown since 2020 (new interface ids, new slots); the
//! slots here are the ones the title calls, read from its call
//! sites. Slots nobody has needed yet log their offset.
//!
//! Submitted requests of every queue run on one pool of workers, as the
//! console's hardware runs them: in parallel, started in queue order,
//! queues served by weighted round robin over their priorities (about 10x
//! per level, counted in bytes), with at most the staging buffer's worth of
//! compressed source in flight. Each request reads its source (a file or
//! memory), inflates zlib data and/or unpacks BCPack data, and writes the
//! destination, an address (a request whose destination is physical pages
//! fails, [`execute`]). Completion is what stays
//! in order: a status entry is written once every request enqueued before
//! it on its queue has finished, with the first failure (in queue order)
//! since the previous status entry, or success.
//!
//! A BCPack request from a file is served from the decoded-result store
//! when it holds the same request's bytes, and its decoded bytes are kept
//! there when not ([`store`]); every other request is decoded.
//! Diagnostics builds count the requests and their time ([`stats`]).
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_void};
use std::os::windows::fs::FileExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::Duration;

use larp_formats::bcpack::{self, Tables};
use larp_gpu::mips::Destination;

mod catchup;
mod control_glyphs;
mod destinations;
mod inflated;
mod stats;
mod store;

use stats::{Phase, Served, Stamp};

use super::xasync::{E_INVALIDARG, E_NOTIMPL, E_PENDING};
use super::xgameruntime::{Guid, HRESULT, Methods, Object, S_OK, add_ref, missing, put};
use crate::{HleModule, hle_export};

/// Supplies the LX icon library to the title's decoded movie loader.
pub fn redraw_lx_control_glyphs(movie: &[u8]) -> Option<Vec<u8>> {
    control_glyphs::redraw(movie)
}

/// The factory interface the title asks for.
const FACTORY: Guid = Guid::new(
    0x6295_9d11,
    0xd45f,
    0x4884,
    [0xa0, 0xa3, 0xf7, 0x86, 0x2e, 0xa2, 0x43, 0xae],
);
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_HANDLE_EOF)`: the source ends early.
const END_OF_FILE: HRESULT = 0x8007_0026_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_INVALID_DATA)`: a bad compressed stream.
const INVALID_DATA: HRESULT = 0x8007_000D_u32 as i32;

type Out = *mut *mut c_void;

static FACTORY_OBJECT: Object = Object::new("dstorage factory", &FACTORY_VTABLE);

pub extern "system" fn DStorageGetFactory(iid: *const Guid, out: Out) -> HRESULT {
    // SAFETY: the title passes a GUID (null tolerated).
    match unsafe { iid.as_ref() } {
        Some(&iid) if iid == FACTORY => {
            put(out, std::ptr::from_ref(&FACTORY_OBJECT).cast_mut().cast())
        }
        iid => {
            tracing::warn!(iid = ?iid.map(Guid::to_string), "DStorageGetFactory: unknown interface");
            E_NOINTERFACE
        }
    }
}

/// One of our objects with state: the runtime's object header (method
/// table first), a reference count, then `T`.
#[repr(C)]
struct Instance<T> {
    base: Object,
    refs: AtomicU32,
    state: T,
}

impl<T> Instance<T> {
    fn create(base: Object, state: T) -> *mut c_void {
        Box::into_raw(Box::new(Instance {
            base,
            refs: AtomicU32::new(1),
            state,
        }))
        .cast()
    }
}

extern "system" fn add_ref_instance<T>(this: *const Instance<T>) -> u32 {
    // SAFETY: an instance we created and the title still holds.
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

extern "system" fn release<T>(this: *mut Instance<T>) -> u32 {
    // SAFETY: as above.
    let left = unsafe { &*this }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference; created by `Instance::create`.
        drop(unsafe { Box::from_raw(this) });
    }
    left
}

fn iid_text(iid: *const Guid) -> String {
    // SAFETY: the title passes a GUID (null tolerated).
    unsafe { iid.as_ref() }.map_or_else(|| "null".into(), Guid::to_string)
}

/// `HRESULT_FROM_WIN32` of a host error.
fn from_win32(error: &std::io::Error) -> HRESULT {
    error
        .raw_os_error()
        .map_or(E_INVALIDARG, |e| (0x8007_0000 | (e as u32 & 0xffff)) as i32)
}

// The factory.

type Factory = *const Object;

/// Opens `path` for reading; the file object owns the handle.
extern "system" fn open_file(_: Factory, path: *const u16, iid: *const Guid, out: Out) -> HRESULT {
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_ALL: u32 = 1 | 2 | 4;
    const OPEN_EXISTING: u32 = 3;
    if path.is_null() {
        return E_INVALIDARG;
    }
    // Goes through `files`, so paths on our virtual drives work too.
    let handle = super::files::CreateFileW(
        path,
        GENERIC_READ,
        FILE_SHARE_ALL,
        std::ptr::null(),
        OPEN_EXISTING,
        0,
        std::ptr::null_mut(),
    );
    // SAFETY: the title passes a NUL-terminated path.
    let name = unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
    };
    if handle as isize == -1 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(path = name, %error, "dstorage: opening a file failed");
        return from_win32(&error);
    }
    // SAFETY: a handle we just opened and nobody else owns.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    let seeks = if side_by_side_reads() { seek_penalty(&file) } else { None };
    tracing::debug!(path = name, iid = iid_text(iid), seek_penalty = ?seeks, "dstorage: file opened");
    let id = store::FileId::of(&name, &file);
    let state = File::new(file, seeks, id, control_glyphs::is_archive(&name), &name);
    let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
    put(out, file)
}

/// `(capacity, name, iid, out)`.
extern "system" fn create_status_array(
    _: Factory,
    capacity: u32,
    name: *const c_char,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    tracing::debug!(
        capacity,
        name = text(name),
        iid = iid_text(iid),
        "dstorage: status array"
    );
    let entries = (0..capacity).map(|_| AtomicI32::new(S_OK)).collect();
    let array = Instance::create(
        Object::new("dstorage status array", &STATUS_VTABLE),
        StatusArray { entries },
    );
    put(out, array)
}

/// The queue's description: as in 2020 (source type, capacity, priority,
/// name), plus a field the title sets to 1.
#[repr(C)]
struct QueueDesc {
    source_type: u64,
    capacity: u16,
    priority: i8,
    name: *const c_char,
    unknown: u64,
}

extern "system" fn create_queue(
    _: Factory,
    desc: *const QueueDesc,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    // SAFETY: the title passes its description (null tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let name = text(desc.name);
    tracing::debug!(
        source = desc.source_type,
        capacity = desc.capacity,
        priority = desc.priority,
        name,
        unknown = desc.unknown,
        iid = iid_text(iid),
        "dstorage: queue"
    );
    let Some(scheduler) = scheduler() else {
        return E_OUTOFMEMORY;
    };
    let mut lanes = scheduler.lock();
    let id = lanes.next_id;
    lanes.next_id += 1;
    let lane = Lane::new(desc.priority, desc.capacity);
    lanes.lanes.insert(id, lane);
    drop(lanes);
    put(
        out,
        Instance::create(Object::new("dstorage queue", &QUEUE_VTABLE), Queue { id }),
    )
}

/// The staging size override in MiB, clamped to the documented 16..512
/// (None leaves the title's requested size). The parse is widened to
/// `u128` so a value past `u64` clamps like a valid-huge one instead of
/// falling through to the default.
fn staging_mb(value: Option<&str>) -> Option<u64> {
    let mb = value?.trim().parse::<u128>().ok()?;
    Some(mb.clamp(16, 512) as u64)
}

fn staging_override() -> Option<u64> {
    static BYTES: OnceLock<Option<u64>> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let value = std::env::var("LARP_DSTORAGE_STAGING_MB")
            .or_else(|_| std::env::var("LARP_DSTORAGE_STAGING_MB"))
            .ok();
        staging_mb(value.as_deref()).map(|mb| mb << 20)
    })
}

/// The title asks for 32 MiB and stops if this fails.
extern "system" fn set_staging_buffer_size(_: Factory, size: u32) -> HRESULT {
    let effective = staging_override().unwrap_or_else(|| u64::from(size));
    tracing::debug!(requested = size, effective, "dstorage: staging buffer size");
    if let Some(scheduler) = scheduler() {
        scheduler.lock().staging = effective;
    }
    S_OK
}

fn text(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated name from the title.
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

static FACTORY_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),            // 0x18 (2020: queue creation)
    open_file as *const (),               // 0x20
    create_status_array as *const (),     // 0x28
    missing::<6> as *const (),            // 0x30 (2020: CPU affinity)
    missing::<7> as *const (),            // 0x38 (2020: debug flags)
    set_staging_buffer_size as *const (), // 0x40
    missing::<9> as *const (),
    create_queue as *const (), // 0x50
    missing::<11> as *const (),
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

// Files.

struct File {
    file: std::fs::File,
    glyph_archive: bool,
    archive_name: String,
    /// Handles the workers read through, reopened from `file` and given
    /// back after each read. A synchronous handle runs one read at a time,
    /// so workers sharing `file` would wait for each other's reads.
    readers: Mutex<Vec<std::fs::File>>,
    /// No more handles are opened: `file` is on a drive that seeks (or one
    /// the host can't tell), or the host refused to reopen it. Reads that
    /// find `readers` empty go through `file`, one at a time as before.
    no_readers: AtomicBool,
    /// What the decoded-result store knows it by (`None`: its size and
    /// time could not be read; nothing of it is stored).
    id: Option<store::FileId>,
    /// The file's length, asked of the host once ([`File::len`]).
    len: std::sync::OnceLock<u64>,
    /// Where the host has it, to open it again when its drive went away and came back.
    path: Option<std::path::PathBuf>,
    /// The file opened again ([`File::open_again`]); reads go through it from then on.
    again: RwLock<Option<Arc<std::fs::File>>>,
    /// Its drive did not come back within [`AGAIN`]: later reads fail without the waits.
    lost: AtomicBool,
}

/// The waits before a read that failed for its drive is tried again, each through the file
/// opened anew: a USB or a loose drive is back within a few seconds or not at all, and the
/// title's watchdog ends a run that stands still for 30.
const AGAIN: [Duration; 5] = [
    Duration::from_millis(100),
    Duration::from_millis(400),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(3),
];

/// Whether a read failed for its drive, not for what was asked: not ready, a bad sector, a
/// general failure, gone from the network, timed out, no such device, a hardware error, the
/// volume changed under the file, an input/output error, not connected.
fn the_drive_failed(hr: HRESULT) -> bool {
    let hr = hr as u32;
    hr >> 16 == 0x8007 && matches!(hr & 0xffff, 21 | 23 | 31 | 55 | 121 | 433 | 483 | 1006 | 1117 | 1167)
}

/// Whether a read failed for want of the system's resources (memory, pool, quotas, the commit
/// limit: errors 8, 14 and 1450-1455): on a PC short of memory they pass, and the read is tried
/// again as one the drive failed is, the file kept (Clancy 1.9.2).
fn short_of_resources(hr: HRESULT) -> bool {
    let hr = hr as u32;
    hr >> 16 == 0x8007 && matches!(hr & 0xffff, 8 | 14 | 1450..=1455)
}

/// The path `file` has on the host.
fn path_of(file: &std::fs::File) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut name = vec![0u16; 1024];
    // SAFETY: an open handle and a buffer of the length given.
    let len = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), name.len() as u32, 0) } as usize;
    (1..name.len()).contains(&len).then(|| std::ffi::OsString::from_wide(&name[..len]).into())
}

// Mothercore 993984a: allow an SSD comparison with the same single-handle
// path used on rotational or unidentified storage, without a rebuild.
fn side_by_side_reads() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let enabled = !std::env::var("LARP_DSTORAGE_SIDE_BY_SIDE").is_ok_and(|value| {
            let value = value.trim();
            value == "0" || value.eq_ignore_ascii_case("off")
        });
        tracing::debug!(enabled, "dstorage: side-by-side SSD reads (LARP_DSTORAGE_SIDE_BY_SIDE)");
        enabled
    })
}

impl File {
    /// `seeks`: whether the drive under `file` pays for seeks (`None`: the
    /// host can't tell). Reads go side by side only where it's known not to.
    fn new(
        file: std::fs::File,
        seeks: Option<bool>,
        id: Option<store::FileId>,
        glyph_archive: bool,
        name: &str,
    ) -> Self {
        let path = path_of(&file);
        Self {
            file,
            glyph_archive,
            archive_name: name.rsplit(['\\', '/']).next().unwrap_or(name).to_owned(),
            readers: Mutex::new(Vec::new()),
            no_readers: AtomicBool::new(seeks != Some(false) || !side_by_side_reads()),
            id,
            len: std::sync::OnceLock::new(),
            path,
            again: RwLock::new(None),
            lost: AtomicBool::new(false),
        }
    }

    /// The file opened again, if it was.
    fn opened_again(&self) -> Option<Arc<std::fs::File>> {
        self.again.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Opens the file by its path: handles of before its drive went away stay dead.
    fn open_again(&self) {
        if let Some(path) = &self.path
            && let Ok(file) = std::fs::File::open(path)
        {
            *self.again.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(file));
        }
    }

    /// Its name without its folders, for reports.
    fn name(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_name()).map_or_else(|| "a file".to_owned(), |n| n.to_string_lossy().into_owned())
    }

    /// The file's length: asked of the host at the first read and kept (the
    /// title's files are read-only archives).
    fn len(&self) -> std::io::Result<u64> {
        if let Some(&len) = self.len.get() {
            return Ok(len);
        }
        let again = self.opened_again();
        let len = again.as_deref().unwrap_or(&self.file).metadata()?.len();
        Ok(*self.len.get_or_init(|| len))
    }

    /// A handle of its own for one read: a returned one, else `file`
    /// reopened (`None` if the host refuses; read through `file` then).
    fn reader(&self) -> Option<std::fs::File> {
        if let Some(reader) = self.readers.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Some(reader);
        }
        if self.no_readers.load(Ordering::Relaxed) {
            return None;
        }
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, ReOpenFile};
        const GENERIC_READ: u32 = 0x8000_0000;
        // SAFETY: `file` is an open handle; the new one is ours alone.
        let handle = unsafe {
            ReOpenFile(
                self.file.as_raw_handle(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                0,
            )
        };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            if !self.no_readers.swap(true, Ordering::Relaxed) {
                tracing::debug!(error = %std::io::Error::last_os_error(), "dstorage: reopening a file failed");
            }
            return None;
        }
        // SAFETY: a handle we just opened and nobody else owns.
        Some(unsafe { std::fs::File::from_raw_handle(handle) })
    }
}

/// Whether the drive under `file` pays for seeks (a spinning disk), where
/// reads side by side could cost more seeks than they save. `None` if the
/// host can't tell.
fn seek_penalty(file: &std::fs::File) -> Option<bool> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFinalPathNameByHandleW, OPEN_EXISTING, VOLUME_NAME_GUID,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
        StorageDeviceSeekPenaltyProperty,
    };
    // `\\?\Volume{...}\the\path`: the volume is the part before the 4th `\`.
    let mut path = vec![0u16; 512];
    loop {
        // SAFETY: `path` holds `path.len()` characters.
        let n = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle(), path.as_mut_ptr(), path.len() as u32, VOLUME_NAME_GUID)
        } as usize;
        match n {
            0 => return None,
            n if n >= path.len() => path.resize(n + 1, 0),
            n => break path.truncate(n),
        }
    }
    let end = path.iter().enumerate().filter(|&(_, &c)| c == u16::from(b'\\')).nth(3)?.0;
    path.truncate(end);
    path.push(0);
    // SAFETY: a NUL-terminated path; no access is asked, only queries.
    let handle = unsafe {
        CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: a handle we just opened and nobody else owns; closed on drop.
    let volume = unsafe { std::fs::File::from_raw_handle(handle) };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut size = 0u32;
    // SAFETY: both buffers are the sizes passed; the call is synchronous.
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of_val(&query) as u32,
            (&raw mut answer).cast(),
            size_of_val(&answer) as u32,
            &mut size,
            std::ptr::null_mut(),
        )
    };
    (ok != 0 && size as usize >= size_of_val(&answer)).then_some(answer.IncursSeekPenalty)
}

static FILE_VTABLE: Methods<8> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<File> as *const (),
    release::<File> as *const (),
    missing::<3> as *const (),
    missing::<4> as *const (),
    missing::<5> as *const (),
    missing::<6> as *const (),
    missing::<7> as *const (),
]);

// Status arrays.

struct StatusArray {
    entries: Box<[AtomicI32]>,
}

type Array = *mut Instance<StatusArray>;

/// The result of the requests before entry `index`: pending, the first
/// failure, or success.
extern "system" fn status_result(this: Array, index: u32) -> HRESULT {
    // SAFETY: an array we created and the title still holds.
    let entries = &unsafe { &*this }.state.entries;
    let result = entries
        .get(index as usize)
        .map_or(E_INVALIDARG, |e| e.load(Ordering::Acquire));
    if result == E_PENDING {
        // The title waits: late requests' workers are looked at.
        catchup::look();
        if catchup::call_for_help()
            && let Some(scheduler) = scheduler()
        {
            scheduler.help.notify_one();
        }
    }
    result
}

/// The title polls this (entry 0, a `Sleep(1)` loop) and never
/// reads the result itself.
extern "system" fn is_complete(this: Array, index: u32) -> bool {
    status_result(this, index) != E_PENDING
}

static STATUS_VTABLE: Methods<5> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<StatusArray> as *const (),
    release::<StatusArray> as *const (),
    is_complete as *const (),   // 0x18
    status_result as *const (), // 0x20
]);

// Queues.

/// A queue object: its lane in the scheduler.
struct Queue {
    id: u64,
}

impl Drop for Queue {
    fn drop(&mut self) {
        close_lane(self.id);
    }
}

type QueueRef = *const Instance<Queue>;

/// Every queue's requests, run by a pool of workers.
struct Scheduler {
    lanes: Mutex<Lanes>,
    /// Requests to start, or staging space freed.
    work: Condvar,
    /// A request finished (for full queues and `close`).
    finished: Condvar,
    /// Requests pile up or are late: the helpers take some ([`catchup::needs_help`]).
    help: Condvar,
}

/// Priority weights per class (low, normal, high and real-time), as the
/// console's: about 10x per level, counted against request sizes.
const PRIORITY_CLASSES: usize = 4;
const COST: [u64; PRIORITY_CLASSES] = [1000, 100, 10, 1];
/// The console's default staging buffer.
const STAGING: u64 = 32 << 20;

/// Let short reads use spare staging while the first larger read is waiting.
/// Once the allowance is spent, let the running reads drain.
const MAX_STAGING_OVERTAKES: usize = 4;

#[derive(Clone, Copy)]
struct StagingWait {
    lane: u64,
    seq: u64,
    overtakes: usize,
}

struct Lanes {
    lanes: HashMap<u64, Lane>,
    destinations: destinations::Destinations,
    next_id: u64,
    /// Submission order over all queues.
    next_seq: u64,
    /// Bytes of staging held by running requests, and the limit.
    staged: u64,
    staging: u64,
    /// A start waited for staging space since the last finish.
    starved: bool,
    staging_wait: Option<StagingWait>,
    /// Weighted round robin: each class's virtual time (bytes × cost), and
    /// the time of the last start; within a class, the lane clock of the
    /// last start.
    clock: [u64; PRIORITY_CLASSES],
    now: u64,
    lane_now: [u64; PRIORITY_CLASSES],
    /// Submitted reads no worker has taken, over every lane.
    waiting: usize,
    /// The least bytes to a status entry go first (`LARP_DSTORAGE_URGENT`), and the reads
    /// started so.
    urgent: bool,
    turns: u64,
}

/// A queue's requests in the scheduler.
struct Lane {
    class: usize,
    capacity: usize,
    /// Bytes started, for round robin among the lanes of a class.
    clock: u64,
    /// Enqueued, not yet submitted.
    unsubmitted: Vec<Command>,
    /// Submitted, by sequence number: reads not started (with when they
    /// were submitted, and their destination: [`Command::Read`]), status
    /// entries not written, reads running, and failures not yet reported.
    reads: VecDeque<(u64, QueuedRequest, Stamp, Option<Destination>)>,
    statuses: VecDeque<(u64, Status)>,
    /// Bytes of the reads not started before each status entry that has any, by its sequence
    /// number; and of those after the last one.
    batches: VecDeque<(u64, u64)>,
    loose: u64,
    /// Reads running, each with its destination range if it names an
    /// address ([`Request::address_destination`]).
    running: BTreeMap<u64, Option<(usize, usize)>>,
    failures: BTreeMap<u64, HRESULT>,
    closed: bool,
}

// SAFETY: requests point into title memory and our own objects; file sources
// and status arrays count their references atomically, and title buffers stay
// valid until the title has seen them complete.
unsafe impl Send for Lane {}

/// A read a worker runs.
struct Job {
    lane: u64,
    seq: u64,
    request: QueuedRequest,
    /// Its destination ([`Command::Read`]), taken when it has run.
    into: Option<Destination>,
    staging: u64,
    queued: Stamp,
}

// SAFETY: as for `Lane`.
unsafe impl Send for Job {}

/// The scheduler, with its workers started on first use; `None` if not
/// even one worker could start.
fn scheduler() -> Option<&'static Scheduler> {
    static SCHEDULER: OnceLock<Option<Scheduler>> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    static STARTED_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let scheduler = SCHEDULER
        .get_or_init(|| {
            Some(Scheduler {
                lanes: Mutex::new(Lanes {
                    lanes: HashMap::new(),
                    destinations: Default::default(),
                    next_id: 0,
                    next_seq: 0,
                    staged: 0,
                    staging: staging_override().unwrap_or(STAGING),
                    starved: false,
                    staging_wait: None,
                    clock: [0; PRIORITY_CLASSES],
                    now: 0,
                    lane_now: [0; PRIORITY_CLASSES],
                    waiting: 0,
                    urgent: catchup::policy().urgent,
                    turns: 0,
                }),
                work: Condvar::new(),
                finished: Condvar::new(),
                help: Condvar::new(),
            })
        })
        .as_ref()?;
    STARTED.call_once(|| {
        let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
        // LARP_DSTORAGE_SMALL_CPU=1 (off): four workers at most on 12 logical processors or fewer, six with 24 GB or more.
        let default_workers = if larp_core::switch::on("LARP_DSTORAGE_SMALL_CPU") {
            larp_gpu::pipeline::dstorage_workers_small_cpu(logical)
        } else {
            larp_gpu::pipeline::limit_workers_for_ram(logical)
        };
        let workers = std::env::var("LARP_DSTORAGE_WORKERS")
            .or_else(|_| std::env::var("LARP_DSTORAGE_WORKERS"))
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .map(|n| n.clamp(1, 64))
            .unwrap_or(default_workers);
        let started = (0..workers)
            .filter(|&i| {
                std::thread::Builder::new()
                    .name(format!("dstorage {i}"))
                    .spawn(move || work(scheduler, i, false))
                    .is_ok()
            })
            .count();
        STARTED_OK.store(started > 0, std::sync::atomic::Ordering::Release);
        WORKERS.store(started, Ordering::Relaxed);
        if started == 0 {
            tracing::error!("dstorage: failed to start any worker thread");
            return;
        }
        let helpers = (0..catchup::policy().helpers)
            .filter(|&i| {
                std::thread::Builder::new()
                    .name(format!("dstorage helper {i}"))
                    .spawn(move || work(scheduler, workers + i, true))
                    .is_ok()
            })
            .count();
        tracing::info!(workers = started, helpers, "dstorage: workers");
        #[cfg(feature = "diagnostics")]
        larp_gpu::on_report(stats::report);
    });
    if !STARTED_OK.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    Some(scheduler)
}

impl Scheduler {
    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wakes the helpers where they are needed: one, or all (`every`).
    fn call_help(&self, lanes: &Lanes, every: bool) {
        if catchup::policy().helpers != 0 && needs_help(lanes) {
            if every { self.help.notify_all() } else { self.help.notify_one() }
        }
    }
}

/// Workers that always take requests (for [`catchup::needs_help`]).
static WORKERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn needs_help(lanes: &Lanes) -> bool {
    let age = lanes.oldest_waiting().map(|s| s.at().elapsed());
    catchup::needs_help(lanes.waiting, age, WORKERS.load(Ordering::Relaxed))
}

/// Keeps BCPack requests' decoded bytes in `dir` (a folder of the cache)
/// across runs ([`store`]).
pub fn use_cache(dir: std::path::PathBuf) {
    store::open(dir);
}

/// Alias of [`use_cache`] with the CLI's own verb, for `larp bcpack-warm`.
pub fn open_cache(dir: std::path::PathBuf) {
    store::open(dir);
}

/// Read-only snapshot of the decoded-result store, for `larp bcpack-warm`.
pub fn cache_stats() -> CacheStats {
    store::stats_now()
}

pub use store::{Stats as CacheStats, StoreState as CacheState};

/// Requests waiting for a worker and running, over every queue.
#[cfg(feature = "diagnostics")]
fn depth_now() -> (usize, usize) {
    let Some(scheduler) = scheduler() else {
        return (0, 0);
    };
    let lanes = scheduler.lock();
    lanes
        .lanes
        .values()
        .fold((0, 0), |(w, r), l| (w + l.reads.len(), r + l.running.len()))
}

/// A worker: runs the next read of the most deserving queue.
/// A `helper` ([`catchup`]), the `slot`th thread of the pool, takes them only while the others
/// need it.
fn work(scheduler: &'static Scheduler, slot: usize, helper: bool) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_NORMAL};
    // SAFETY: the pseudo-handle names this worker only. NORMAL, not below, so Windows never
    // starves world/map streaming behind the title's threads on 6C/12T CPUs (MiniXS#501).
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL) };
    // `LARP_DSTORAGE_PRIORITY=<-2..2>` (from jaxe v2026.12.13.1): another priority for the
    // workers; unset, the normal one above stays.
    let asked = std::env::var("LARP_DSTORAGE_PRIORITY").ok().and_then(|v| v.trim().parse::<i32>().ok());
    if let Some(priority) = asked.map(|p| p.clamp(-2, 2)) {
        // SAFETY: as above.
        unsafe { SetThreadPriority(GetCurrentThread(), priority) };
    }
    catchup::enter(slot);
    let mut lanes = scheduler.lock();
    loop {
        let job = if helper && !needs_help(&lanes) { None } else { lanes.start() };
        let Some(job) = job else {
            if helper {
                // Its buffers are not held while it sleeps.
                PLAIN_FILE_SCRATCH.with_borrow_mut(|b| *b = Vec::new());
                PACKED_SCRATCH.with_borrow_mut(|b| *b = Vec::new());
            }
            let signal = if helper { &scheduler.help } else { &scheduler.work };
            lanes = signal.wait(lanes).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        scheduler.call_help(&lanes, false);
        drop(lanes);
        catchup::runs(slot, Some(job.queued.at()));
        catchup::look();
        lanes = run_job(scheduler, job, execute, larp_gpu::mips::landed);
        catchup::runs(slot, None);
        drop(lanes);
        catchup::look();
        lanes = scheduler.lock();
        // The read is finished and published; before the next one the worker leaves the
        // processors to the translators a submission waits for (`LARP_DSTORAGE_YIELD_MS`,
        // from Bogdy V2.4.0; off by default).
        if yield_cap_ms() != 0 && larp_gpu::thin_submitting() {
            drop(lanes);
            yield_to_translators();
            lanes = scheduler.lock();
        }
    }
}

/// `LARP_DSTORAGE_YIELD_MS=N` (unset or 0: off): after each read, a decompression worker
/// waits (in 0.25 ms steps, at most N ms, 20 at most) while a submission of the title is
/// waiting for the translators of its lists, so the workers do not share the processors
/// with the threads the frame is waiting for. Reads are only delayed, never dropped or
/// reordered.
fn yield_cap_ms() -> u64 {
    static CAP: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let ms = yield_ms_for(std::env::var("LARP_DSTORAGE_YIELD_MS").ok().as_deref());
        if ms != 0 {
            tracing::info!(ms, "dstorage: workers yield to the list translators while a submission waits (LARP_DSTORAGE_YIELD_MS)");
        }
        ms
    })
}

fn yield_ms_for(asked: Option<&str>) -> u64 {
    asked.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0).min(20)
}

fn yield_to_translators() {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(yield_cap_ms());
    while larp_gpu::thin_submitting() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_micros(250));
    }
}

/// Publishes completion even if reading or landing unwinds, so later reads
/// can proceed on this worker. The scheduler is unlocked during either call.
fn run_job(
    scheduler: &Scheduler,
    mut job: Job,
    read: impl FnOnce(&Request, Option<&Destination>) -> Result<Served, HRESULT>,
    land: impl FnOnce(Destination, bool),
) -> MutexGuard<'_, Lanes> {
    const E_FAIL: HRESULT = 0x8000_4005u32 as i32;

    stats::started(job.queued);
    let mut result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        read(&job.request, job.into.as_ref())
    }))
    .unwrap_or_else(|payload| {
        tracing::error!(
            lane = job.lane, seq = job.seq, tag = job.request.tag,
            offset = job.request.offset, panic = worker_panic_message(&*payload),
            "dstorage: read panicked; completing with E_FAIL"
        );
        Err(E_FAIL)
    });

    if job.staging != 0 && matches!(job.into.as_ref(), Some(Destination::Buffer(_))) {
        // The temporary source and decode buffers are gone before the
        // destination waits for GPU submission.
        let mut available = scheduler.lock();
        available.staged -= std::mem::take(&mut job.staging);
        if std::mem::take(&mut available.starved) {
            scheduler.work.notify_all();
        }
    }

    // Queue the mip copy or mark it failed before publishing completion.
    // A failure while cleaning up a mip does not erase a prior read error.
    if let Some(into) = job.into.take()
        && let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            land(into, result.is_ok());
        }))
    {
        tracing::error!(
            lane = job.lane, seq = job.seq, tag = job.request.tag,
            panic = worker_panic_message(&*payload),
            "dstorage: finishing the mip destination panicked"
        );
        if result.is_ok() {
            result = Err(E_FAIL);
        }
    }

    stats::finished(&job.request, *result.as_ref().unwrap_or(&Served::Failed));
    // Every build: counted for the session watch's minute line.
    larp_gpu::cardmem::storage_request_done(result.is_ok());
    // Drop our file reference outside the scheduler lock and before
    // publishing status to the title.
    job.request.release_file();
    let mut lanes = scheduler.lock();
    lanes.finish(&job, result.map(drop));
    if std::mem::take(&mut lanes.starved) {
        scheduler.work.notify_all();
    }
    scheduler.finished.notify_all();
    lanes
}

fn worker_panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("panic without a string payload")
}

impl Lanes {
    /// When the oldest read no worker has taken was submitted: the first of some lane, as a
    /// lane's are in the order of their Submits.
    fn oldest_waiting(&self) -> Option<Stamp> {
        self.lanes.values().filter_map(|l| l.reads.front()).map(|r| r.2).min_by_key(|s| s.at())
    }

    /// The reads waiting have changed: said to the look for late requests.
    fn waiting_changed(&self) {
        if catchup::policy() != catchup::Policy::default() {
            catchup::waits(self.oldest_waiting().map(Stamp::at));
        }
    }

    /// Starts a lane's front read in virtual-time order. A large read that is
    /// waiting for space may let a bounded number of shorter reads through.
    fn start(&mut self) -> Option<Job> {
        if self.staging_wait.is_some_and(|wait| {
            self.lanes.get(&wait.lane).and_then(|lane| lane.reads.front())
                .is_none_or(|(seq, ..)| *seq != wait.seq)
        }) {
            self.staging_wait = None;
        }

        let clock = self.clock;
        let staged = self.staged;
        let capacity = self.staging;
        let fits = |bytes: u64| staged == 0 || staged.saturating_add(bytes) <= capacity;
        // Within a class: the lane that has started the fewest bytes; on request
        // (`LARP_DSTORAGE_URGENT`), the one nearest its next status entry, or the oldest read.
        let urgent = self.urgent;
        let oldest = self.turns % catchup::OLDEST_EVERY == catchup::OLDEST_EVERY - 1;
        let order = |l: &Lane| match (urgent, oldest) {
            (false, _) => l.clock,
            (true, false) => l.bytes_to_status(),
            (true, true) => 0,
        };
        let available = || {
            self.lanes.iter().filter_map(|(&id, lane)| {
                let (seq, request, ..) = lane.reads.front()?;
                let rank = (clock[lane.class], lane.class, order(lane), *seq);
                Some((rank, id, *seq, staging_bytes(request)))
            })
        };
        let (_, winner, seq, bytes) = available().min_by_key(|&(rank, ..)| rank)?;
        let id = if fits(bytes) {
            if self.staging_wait.is_some_and(|wait| wait.seq == seq) {
                self.staging_wait = None;
            }
            winner
        } else {
            let overtakes = self.staging_wait.map_or(0, |wait| wait.overtakes);
            let alternative = if overtakes < MAX_STAGING_OVERTAKES {
                available().filter(|&(_, _, _, cost)| fits(cost)).min_by_key(|&(rank, ..)| rank)
            } else {
                None
            };
            let Some((_, id, _, _)) = alternative else {
                self.staging_wait = Some(StagingWait { lane: winner, seq, overtakes });
                self.starved = true;
                stats::refused();
                return None;
            };
            self.staging_wait = Some(StagingWait { lane: winner, seq, overtakes: overtakes + 1 });
            id
        };
        let lane = self.lanes.get_mut(&id)?;
        let class = lane.class;
        let (seq, request, queued, into) = lane.reads.pop_front()?;
        let staging = staging_bytes(&request);
        lane.running.insert(seq, request.address_destination());
        self.staged += staging;
        let size = cost_bytes(&request);
        lane.batch_started(size);
        self.now = self.now.max(self.clock[class]);
        self.clock[class] += size * COST[class];
        self.lane_now[class] = self.lane_now[class].max(lane.clock);
        lane.clock += size;
        self.waiting = self.waiting.saturating_sub(1);
        self.turns += 1;
        self.waiting_changed();
        Some(Job {
            lane: id,
            seq,
            request,
            into,
            staging,
            queued,
        })
    }

    fn finish(&mut self, job: &Job, result: Result<(), HRESULT>) {
        self.staged -= job.staging;
        if let Some(lane) = self.lanes.get_mut(&job.lane) {
            if let Some(dest) = lane.running.remove(&job.seq) { self.destinations.remove(dest); }
            if let Err(hr) = result {
                lane.failures.insert(job.seq, hr);
            }
            lane.flush();
        }
    }

    /// Moves a queue's enqueued commands to the workers (on the title's
    /// Submit, or because the queue fills).
    fn submit(&mut self, id: u64) {
        let Some(class) = self.lanes.get(&id).map(|l| l.class) else {
            return;
        };
        // A class that had nothing waiting starts from now, not from the
        // credit it left behind.
        if !self
            .lanes
            .values()
            .any(|l| l.class == class && !l.reads.is_empty())
        {
            self.clock[class] = self.clock[class].max(self.now);
        }
        let Some(lane) = self.lanes.get_mut(&id) else {
            return;
        };
        if lane.reads.is_empty() {
            lane.clock = lane.clock.max(self.lane_now[class]);
        }
        let now = Stamp::now();
        for command in std::mem::take(&mut lane.unsubmitted) {
            let seq = self.next_seq;
            self.next_seq += 1;
            match command {
                Command::Read(request, into) => {
                    lane.loose += cost_bytes(&request);
                    self.waiting += 1;
                    lane.reads.push_back((seq, request, now, into));
                }
                Command::Status(mut status) => {
                    status.submitted = now;
                    if lane.loose > 0 {
                        lane.batches.push_back((seq, std::mem::take(&mut lane.loose)));
                    }
                    lane.statuses.push_back((seq, status));
                }
            }
        }
        lane.flush();
        stats::depth(self.waiting);
        self.waiting_changed();
    }
}

impl Lane {
    fn new(priority: i8, capacity: u16) -> Lane {
        Lane {
            class: priority.clamp(-1, 2).wrapping_add(1) as usize,
            capacity: usize::from(capacity),
            clock: 0,
            unsubmitted: Vec::new(),
            reads: VecDeque::new(),
            statuses: VecDeque::new(),
            batches: VecDeque::new(),
            loose: 0,
            running: BTreeMap::new(),
            failures: BTreeMap::new(),
            closed: false,
        }
    }

    /// Bytes of reads still to start before the lane's next status entry that waits for any (of
    /// all of them, where none does).
    fn bytes_to_status(&self) -> u64 {
        self.batches.front().map_or(self.loose, |b| b.1)
    }

    /// The first read of `size` ([`cost_bytes`]) started: it leaves its batch.
    fn batch_started(&mut self, size: u64) {
        match self.batches.front_mut() {
            Some((_, left)) => {
                *left = left.saturating_sub(size);
                if *left == 0 {
                    self.batches.pop_front();
                }
            }
            None => self.loose = self.loose.saturating_sub(size),
        }
    }

    /// Requests and status entries held, submitted or not.
    fn entries(&self) -> usize {
        self.unsubmitted.len() + self.reads.len() + self.statuses.len() + self.running.len()
    }

    /// Writes the status entries whose earlier reads have all finished.
    fn flush(&mut self) {
        while let Some(&(seq, _)) = self.statuses.front() {
            let waiting = self.reads.front().map(|r| r.0);
            if waiting.into_iter().chain(self.running.first_key_value().map(|r| *r.0)).any(|s| s < seq) {
                return;
            }
            let Some((_, status)) = self.statuses.pop_front() else {
                return;
            };
            let later = self.failures.split_off(&seq);
            let first = std::mem::replace(&mut self.failures, later)
                .into_values()
                .next();
            status
                .entry()
                .store(first.unwrap_or(S_OK), Ordering::Release);
            stats::status_written(status.submitted);
        }
    }
}

/// What a request counts for between the lanes, in bytes.
fn cost_bytes(request: &Request) -> u64 {
    u64::from(request.destination_size.max(request.source_size)).max(1)
}

/// Staging bytes a request holds while it runs: what it buffers between
/// the file and the destination. Plain file reads have a bounce buffer too;
/// zlib before BCPack also holds the inflated source alongside the input.
fn staging_bytes(request: &Request) -> u64 {
    let file = request.options & MEMORY_SOURCE == 0;
    let two_stages = request.options & ZLIB != 0 && request.options & BCPACK != 0;
    u64::from(file) * u64::from(request.source_size)
        + u64::from(two_stages) * u64::from(request.intermediate_size)
}

/// Notifies `larp_gpu::mips` that an unrun read's transient mip buffer failed
/// so its buffer and open mip-change counter are released. Must be called
/// without holding the scheduler lock.
fn drop_unrun(command: Command) {
    if let Command::Read(_, Some(into)) = command {
        larp_gpu::mips::landed(into, false);
    }
}

/// Ends a queue: what was not started is dropped, and this waits for the
/// reads already running (they write title memory).
fn close_lane(id: u64) {
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut dropped = Vec::new();
    let mut dropped_requests = Vec::new();
    let mut lanes = scheduler.lock();
    let Lanes { lanes: queues, destinations, waiting, .. } = &mut *lanes;
    let Some(lane) = queues.get_mut(&id) else {
        return;
    };
    lane.closed = true;
    *waiting = waiting.saturating_sub(lane.reads.len());
    for command in lane.unsubmitted.drain(..) {
        if let Command::Read(r, into) = command {
            destinations.remove(r.address_destination());
            dropped_requests.push(r);
            if let Some(into) = into {
                dropped.push(into);
            }
        }
    }
    for (_, r, _, into) in lane.reads.drain(..) {
        destinations.remove(r.address_destination());
        dropped_requests.push(r);
        if let Some(into) = into {
            dropped.push(into);
        }
    }
    lane.batches.clear();
    lane.loose = 0;
    lane.statuses.clear(); // releases their arrays
    lanes.waiting_changed();
    while lanes.lanes.get(&id).is_some_and(|l| !l.running.is_empty()) {
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    lanes.lanes.remove(&id);
    scheduler.finished.notify_all();
    drop(lanes);
    drop(dropped_requests);
    for into in dropped {
        larp_gpu::mips::landed(into, false);
    }
}

/// A read request as the title builds it, 0x48 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct Request {
    options: u64,
    /// An address, or with `PAGE_DESTINATION` an array of 64 KiB page
    /// numbers (such a request fails, [`execute`]).
    destination: *mut c_void,
    /// With `PAGE_DESTINATION`, the low 16 bits are where in the first page
    /// the destination starts.
    _page_offset: u64,
    destination_size: u32,
    /// Our file object, or with `MEMORY_SOURCE` an address.
    source: *const c_void,
    offset: u64,
    source_size: u32,
    /// Compressed size between two decompression stages; unused here.
    intermediate_size: u32,
    /// Matched by cancellation; the title leaves it 0.
    tag: u64,
    name: *const c_char,
}

impl Request {
    /// The range of title memory the read writes, if it names it by address
    /// (not with `PAGE_DESTINATION`).
    fn address_destination(&self) -> Option<(usize, usize)> {
        (self.options & PAGE_DESTINATION == 0).then_some((self.destination as usize, self.destination_size as usize))
    }

    /// Our file object for a file-backed request (`None` for memory sources,
    /// unsupported options that never dereference `source`, or null).
    fn file_source(&self) -> Option<*mut Instance<File>> {
        (self.options & !(ZLIB | BCPACK) == 0 && !self.source.is_null())
            .then(|| self.source.cast_mut().cast())
    }
}

/// A queued read request, holding a reference on its file source (if any) so
/// releasing an `IDStorageFile` after enqueueing cannot free it while the
/// request is still queued or running.
struct QueuedRequest {
    request: Request,
}

impl QueuedRequest {
    fn new(request: Request) -> Self {
        if let Some(file) = request.file_source() {
            add_ref_instance(file);
        }
        Self { request }
    }

    /// Releases the held file reference early (outside the scheduler lock and
    /// before status completion is published).
    fn release_file(&mut self) {
        if let Some(file) = self.request.file_source() {
            self.request.source = std::ptr::null();
            release(file);
        }
    }
}

impl Drop for QueuedRequest {
    fn drop(&mut self) {
        self.release_file();
    }
}

impl std::ops::Deref for QueuedRequest {
    type Target = Request;

    fn deref(&self) -> &Request {
        &self.request
    }
}

/// Whether a read the layer serves, enqueued and not finished or dropped,
/// writes title memory in `[at, at + len)` by address: the streaming
/// allocator's question before it hands a released block out again
/// (`larp_gpu::pager` `install`).
pub fn destination_in_flight(at: usize, len: usize) -> bool {
    let Some(scheduler) = scheduler() else {
        return false;
    };
    scheduler.lock().destinations.meets(at, len)
}

// Request options.
/// Inflate zlib (RFC 1950) data.
const ZLIB: u64 = 1;
/// Bits 1-4: decode BCPack data of this BC format number (0: none).
const BCPACK: u64 = 0xf << 1;
/// The destination is physical pages: the title's streaming pager's pool
/// named its pages so, and it does not run (`larp_gpu::pager`), so every
/// read names its destination by address. A request with it fails, said
/// once ([`execute`]).
const PAGE_DESTINATION: u64 = 1 << 21;
const MEMORY_SOURCE: u64 = 1 << 22;
// Bits 5-20 select a further transform, bit 23 a source in physical pages;
// The title's packages need neither, so requests with them fail.

enum Command {
    /// A read, with where its address destination lies, asked at its
    /// enqueue (`larp_gpu::mips::destination`; none for page
    /// destinations): from then on the request names that memory, and one
    /// in a mip handle's transient buffer holds the buffer's memory until
    /// the request has run (`larp_gpu::mips::landed`) or is dropped
    /// unrun (a queue closed).
    Read(QueuedRequest, Option<Destination>),
    Status(Status),
}


/// A status entry to write, holding a reference on its array.
struct Status {
    array: Array,
    index: u32,
    /// When the title submitted it.
    submitted: Stamp,
}

impl Drop for Status {
    fn drop(&mut self) {
        release(self.array);
    }
}

impl Status {
    fn entry(&self) -> &AtomicI32 {
        // SAFETY: we hold a reference; the index was checked when enqueued.
        &unsafe { &*self.array }.state.entries[self.index as usize]
    }
}

extern "system" fn enqueue_request(this: QueueRef, request: *const Request) {
    // SAFETY: the title passes its request (null tolerated).
    let Some(&request) = (unsafe { request.as_ref() }) else {
        return;
    };
    let into = request
        .address_destination()
        .map(|(at, len)| larp_gpu::mips::destination(at, len));
    queue(this, Command::Read(QueuedRequest::new(request), into));
}

extern "system" fn enqueue_status(this: QueueRef, array: Array, index: u32) {
    // SAFETY: the title passes an array we created (null tolerated).
    let Some(entries) = (unsafe { array.as_ref() }).map(|a| &a.state.entries) else {
        return;
    };
    let Some(entry) = entries.get(index as usize) else {
        tracing::warn!(index, "dstorage: status entry out of range");
        return;
    };
    entry.store(E_PENDING, Ordering::Release);
    add_ref_instance(array);
    queue(
        this,
        Command::Status(Status {
            array,
            index,
            submitted: Stamp::now(),
        }),
    );
}

/// Adds a command to the queue; blocks while the queue is full. A queue's
/// requests start at the title's Submit and not before.
///
/// The title fills a batch of up to 4,095 requests into a queue of 4,159
/// (`g_xmem_stream_batch_request_limit` 4095, set by sub_1428CB7D0; the
/// queue line in the log says its capacity) and only at its own Submit
/// (`xmem_pager_submit_vfn` 0x1400E88F0) makes their destinations: first
/// `xmem_pager_flush` 0x140F2C470 maps the batch's pages in its CPU window
/// (`XMemMapPhysicalPagesScatter`) and its GPU window (the page-mapping
/// copies) and writes each mapped page's physical frame into
/// `g_xmem_pager_page_frames` (`xmem_pager_set_page_frame` 0x1455AA6A0,
/// called only there), the array a page-destination request names; then
/// it enqueues the status entry and submits. A request started before
/// that reads the page array of the last mapping of those pages (no code
/// clears an entry when a page is unmapped: `xmem_pager_take_page_frame`
/// 0x14221BA60 leaves it) or zeros (`filled`), and an address destination
/// in the CPU window is written before its pages are mapped there: the
/// bytes go to the pages of the range's previous owner, and the pages the
/// title's resource gets keep what they held. The title sees the request
/// complete all the same and places the resource.
///
/// A queue submits on its own only when it is full and the title could
/// otherwise wait for room forever (never with the title's batches, which
/// fit).
fn queue(this: QueueRef, command: Command) {
    // SAFETY: a queue we created and the title still holds.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        drop_unrun(command);
        return;
    };
    let mut lanes = scheduler.lock();
    loop {
        let Some(lane) = lanes.lanes.get(&id).filter(|l| !l.closed) else {
            drop(lanes);
            drop_unrun(command);
            return; // closed: dropped (a status releases its array; mip reads land failed)
        };
        // One slot stays free, as the console's count of empty slots says.
        if lane.entries() + 1 < lane.capacity.max(2) {
            break;
        }
        // Full with commands the title has not submitted: nothing would
        // ever make room. They go now.
        if !lane.unsubmitted.is_empty() {
            lanes.submit(id);
            scheduler.work.notify_all();
            continue;
        }
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    let Lanes { lanes: queues, destinations, .. } = &mut *lanes;
    let Some(lane) = queues.get_mut(&id) else {
        drop(lanes);
        drop_unrun(command);
        return;
    };
    if let Command::Read(r, _) = &command { destinations.add(r.address_destination()); }
    lane.unsubmitted.push(command);
}

extern "system" fn submit(this: QueueRef) {
    let _zone = larp_tracy::zone!("dstorage: the title submits");
    // SAFETY: as above.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    let pending = lanes.lanes.get(&id).map_or(0, |l| l.unsubmitted.len());
    tracing::trace!(commands = pending, "dstorage: submit");
    lanes.submit(id);
    scheduler.call_help(&lanes, true);
    drop(lanes);
    catchup::look();
    // At most one read each can start: a worker per submitted command, not
    // the whole pool to contend for the lock and go back to sleep (a worker
    // that is running takes the next read itself when it finishes).
    for _ in 0..pending.clamp(1, 64) {
        scheduler.work.notify_one();
    }
}

/// Ends the queue whatever its reference count: what was not started never
/// completes, and this returns once the reads already running have
/// finished. The title calls this, not `Release`.
extern "system" fn close(this: QueueRef) {
    // SAFETY: as above.
    close_lane(unsafe { &*this }.state.id);
}

/// Explains source errors separately from invalid options or destinations.
fn source_failure_hint(hr: HRESULT) -> Option<&'static str> {
    match hr {
        INVALID_DATA => Some(
            "the compressed source was rejected; verify the title files and the decompression settings",
        ),
        END_OF_FILE => Some(
            "the requested range extends past the source length; check the request offset and file size",
        ),
        _ => None,
    }
}

/// The file a request reads (none for a memory source, or without one).
fn file_of(request: &Request) -> Option<&File> {
    if request.options & MEMORY_SOURCE != 0 || request.source.is_null() {
        return None;
    }
    // SAFETY: a file object we created; `QueuedRequest` holds a reference on
    // it until the request finishes.
    Some(&unsafe { &*request.source.cast::<Instance<File>>() }.state)
}

/// Says why a request failed; its result.
fn fail(request: &Request, hr: HRESULT, why: &str) -> HRESULT {
    // The file name is only available after execute validates the request.
    // A read from memory or an invalid request carries no file reference.
    let source_file = if matches!(hr, INVALID_DATA | END_OF_FILE)
        && let Some(file) = request.file_source()
    {
        // SAFETY: a queued file read owns a reference until execute returns.
        Some(unsafe { &*file }.state.archive_name.as_str())
    } else {
        None
    };
    tracing::warn!(
        source_file = ?source_file,
        options = format_args!("{:#x}", request.options),
        offset = request.offset,
        source_size = request.source_size,
        destination_size = request.destination_size,
        intermediate_size = request.intermediate_size,
        tag = request.tag,
        name = text(request.name),
        hr = format_args!("{:#010x}", hr as u32),
        hint = ?source_failure_hint(hr),
        "dstorage: request failed: {why}"
    );
    hr
}

/// Victory-xmem 349e79f: keep small temporary reads on the storage worker.
const PLAIN_SCRATCH_LIMIT: usize = 4 << 20;
thread_local! {
    static PLAIN_FILE_SCRATCH: std::cell::RefCell<Vec<u8>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static PACKED_SCRATCH: std::cell::RefCell<Vec<u8>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A file read either fills the whole slice or fails before anything lands.
/// Large requests keep their original, temporary allocation. Reserve exactly
/// so doubling the capacity does not retain more than the bound per worker.
fn with_plain_scratch<T>(size: usize, use_buffer: impl FnOnce(&mut [u8]) -> T) -> T {
    with_scratch(&PLAIN_FILE_SCRATCH, size, use_buffer)
}

fn with_scratch<T>(
    key: &'static std::thread::LocalKey<std::cell::RefCell<Vec<u8>>>,
    size: usize,
    use_buffer: impl FnOnce(&mut [u8]) -> T,
) -> T {
    if size > PLAIN_SCRATCH_LIMIT {
        return use_buffer(&mut vec![0; size]);
    }
    key.with(|scratch| {
        let Ok(mut scratch) = scratch.try_borrow_mut() else {
            return use_buffer(&mut vec![0; size]);
        };
        let additional = size.saturating_sub(scratch.len());
        if size > scratch.capacity() {
            scratch.reserve_exact(additional);
        }
        scratch.resize(size, 0);
        use_buffer(&mut scratch)
    })
}

/// [`execute_once`], and once more from the file where what it read did not unpack: a drive or
/// memory that fails now and then gives other bytes the second time. The title ends itself at a
/// read that failed for good, so its crash report is told which one it was.
fn execute(request: &Request, into: Option<&Destination>) -> Result<Served, HRESULT> {
    let mut done = execute_once(request, into);
    let Some(file) = file_of(request) else { return done };
    if matches!(done, Err(INVALID_DATA)) {
        done = execute_once(request, into);
        if done.is_ok() {
            tracing::warn!(
                file = file.name(),
                offset = request.offset,
                "dstorage: the same data read again was good: this PC's drive or memory gave other bytes the first time"
            );
        }
    }
    if let Err(hr) = done {
        let why = if the_drive_failed(hr) {
            "the drive stopped answering"
        } else if hr == INVALID_DATA || hr == END_OF_FILE {
            "the file is damaged"
        } else {
            "the read failed"
        };
        larp_loader::read_failed(format!("{} at {}, {why} ({:#010x})", file.name(), request.offset, hr as u32));
    }
    done
}

/// Reads, inflates and/or unpacks, and writes one request; how it was
/// served.
fn execute_once(request: &Request, into: Option<&Destination>) -> Result<Served, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: request", "{} B", request.destination_size);
    let options = request.options;
    let fail = |hr: HRESULT, why: &str| fail(request, hr, why);
    if options & PAGE_DESTINATION != 0 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                options = format_args!("{options:#x}"),
                destination_size = request.destination_size,
                name = text(request.name),
                "dstorage: requests that name their destination by physical pages are not supported: they fail \
                 with their destinations unwritten"
            );
        });
        return Err(E_NOTIMPL);
    }
    if options & !(ZLIB | BCPACK | MEMORY_SOURCE) != 0 {
        return Err(fail(E_NOTIMPL, "unsupported options"));
    }
    if request.source.is_null() || request.destination.is_null() {
        return Err(fail(E_INVALIDARG, "no source or destination"));
    }
    let bc = ((options & BCPACK) >> 1) as u8;
    let size = request.destination_size as usize;
    if options & (ZLIB | BCPACK) == 0 {
        if request.source_size > request.destination_size {
            return Err(fail(E_INVALIDARG, "source larger than destination"));
        }
        let size = request.source_size as usize;
        if !matches!(into, Some(Destination::Title | Destination::Buffer(_))) {
            return Err(fail(E_INVALIDARG, "copying"));
        }
        // A file read into a title address is the kernel's write, and the
        // kernel does not fault into the GPU side's guard: a block guarded
        // again between `kernel_write_begins` and the read (the guard over all
        // the views of a page protects other views from other threads) made
        // the read fail with ERROR_INVALID_USER_BUFFER, and the title stops
        // at the failed request (runs amd-C and amd-C2, seconds after the
        // world's first frame). It is read beside and copied in: our copy
        // faults into the guard like the title's own writes.
        // Opening title pages before file I/O leaves them exposed throughout
        // the disk wait, and reports a write even if no bytes could be read.
        let land = |data: Option<&[u8]>| {
            stats::timed(Phase::Write, || {
                into_destination(request, into, size, |out| {
                    if let Some(data) = data {
                        out.copy_from_slice(data);
                    } else {
                        read_into(request, out)?;
                    }
                    Ok(size)
                })
            })
            .map(|()| Served::Plain)
            .map_err(|hr| fail(hr, "copying"))
        };
        if options & MEMORY_SOURCE != 0 {
            return land(None);
        }
        return with_plain_scratch(size, |data| {
            read_into(request, data).map_err(|hr| fail(hr, "reading the plain source"))?;
            if control_glyphs::is_request(request.offset, size) {
                // SAFETY: this branch reads a file source, which read_into used above.
                let source = unsafe { &*request.source.cast::<Instance<File>>() };
                if source.state.glyph_archive {
                    control_glyphs::replace(data);
                }
            }
            land(Some(data))
        });
    }
    if let Some(result) = inflated::read(request, into) {
        return result.map(|()| Served::Decoded);
    }
    let tables = if bc != 0 { Some(bcpack_tables()?) } else { None };
    // The store: a BCPack request from a file it holds is written from
    // there, through the same destination path as a decode.
    let wanted = store::wanted(request, file_id(request));
    let stored = wanted.as_ref().and_then(|w| stats::timed(Phase::Store, || w.get()));
    if let (Some(wanted), Some(stored)) = (&wanted, stored) {
        let bytes = stored.bytes();
        if store::check() {
            let mut decoded = vec![0; size];
            let n = with_unpacked_source(request, bc, |source| unpack(request, bc, tables, source, &mut decoded)).ok();
            wanted.checked(request, bytes, n.map(|n| &decoded[..n]));
        }
        let n = bytes.len().min(size);
        stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                out[..n].copy_from_slice(&bytes[..n]);
                Ok(n)
            })
        })?;
        return Ok(Served::Stored);
    }
    let mut kept = None;
    with_unpacked_source(request, bc, |source| {
        stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                let n = unpack(request, bc, tables, source, out)?;
                if let Some(wanted) = &wanted {
                    kept = stats::timed(Phase::Store, || wanted.keep(&out[..n]));
                }
                Ok(n)
            })
        })
    })?;
    if let (Some(wanted), Some(kept)) = (wanted, kept) {
        wanted.put(kept);
    }
    tracing::trace!(
        options = format_args!("{options:#x}"),
        offset = request.offset,
        size,
        "dstorage: request done"
    );
    Ok(Served::Decoded)
}

/// The store's name for a request's file (none for a memory source).
fn file_id(request: &Request) -> Option<&store::FileId> {
    if request.options & MEMORY_SOURCE != 0 {
        return None;
    }
    // SAFETY: a file object we created; `QueuedRequest` holds a reference on
    // it until the request finishes.
    unsafe { &*request.source.cast::<Instance<File>>() }
        .state
        .id
        .as_ref()
}

/// A compressed request's source as the last stage takes it: read, and
/// with zlib before BCPack (the console's order) inflated.
fn with_unpacked_source<T>(
    request: &Request,
    bc: u8,
    consume: impl FnOnce(&[u8]) -> Result<T, HRESULT>,
) -> Result<T, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: read the source");
    let finish = |source: &[u8]| {
        if bc == 0 || request.options & ZLIB == 0 {
            return consume(source);
        }
        with_scratch(&PACKED_SCRATCH, request.intermediate_size as usize, |packed| {
            let n = inflate(source, packed).map_err(|hr| fail(request, hr, "zlib"))?;
            consume(&packed[..n])
        })
    };
    let size = request.source_size as usize;
    if size == 0 {
        return finish(&[]);
    }
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the request keeps the source alive until consume finishes.
        return finish(unsafe { std::slice::from_raw_parts(request.source.cast(), size) });
    }
    with_file_source(request, finish).map_err(|hr| fail(request, hr, "reading the source"))?
}

/// The last stage into `out` (the destination's size): BCPack with
/// `tables`, else zlib. Returns the bytes it produced.
fn unpack(request: &Request, bc: u8, tables: Option<&Tables>, source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    match tables {
        Some(tables) => stats::timed(Phase::Unpack, || bcpack::decode(bc, source, out, tables))
            .map(|()| out.len())
            .map_err(|e| fail(request, INVALID_DATA, &e.to_string())),
        None => inflate(source, out).map_err(|hr| fail(request, hr, "zlib")),
    }
}

/// Inflates a zlib stream into `out`, returning the bytes written. A stream
/// that ends short of `out` passes: the title's chunks fill it exactly, and
/// nothing says that is required.
fn inflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: inflate");
    stats::timed(Phase::Inflate, || inflate_into(source, out))
}

fn inflate_into(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    thread_local! {
        static INFLATE: std::cell::RefCell<zlib_rs::Inflate> =
            std::cell::RefCell::new(zlib_rs::Inflate::new(true, 15));
    }
    INFLATE.with_borrow_mut(|state| {
        state.reset(true);
        // `Inflate::decompress` cannot distinguish a valid empty stream from
        // an insufficient buffer when `avail_out == 0`, so use a 1-byte scratch
        // destination and verify `written <= out_len` afterward.
        let out_len = out.len();
        let mut scratch = [0u8; 1];
        let dest = if out_len == 0 { &mut scratch[..] } else { out };
        let (mut in_pos, mut out_pos) = (0usize, 0usize);
        let status = loop {
            match state.decompress(
                &source[in_pos..],
                &mut dest[out_pos..],
                zlib_rs::InflateFlush::NoFlush,
            ) {
                Ok(zlib_rs::Status::StreamEnd) => break Ok(zlib_rs::Status::StreamEnd),
                Ok(zlib_rs::Status::Ok) => {
                    let next_in = state.total_in() as usize;
                    let next_out = state.total_out() as usize;
                    if next_in == in_pos && next_out == out_pos {
                        break Ok(zlib_rs::Status::BufError);
                    }
                    in_pos = next_in;
                    out_pos = next_out;
                }
                other => break other,
            }
        };
        let written = state.total_out() as usize;
        match status {
            Ok(zlib_rs::Status::StreamEnd) if written <= out_len => Ok(written),
            other => {
                tracing::debug!(?other, "dstorage: zlib stream");
                Err(INVALID_DATA)
            }
        }
    })
}

/// The BCPack format's constant tables, parsed once for the process. If
/// they do not parse every BCPack request fails: one warning, then debug.
fn bcpack_tables() -> Result<&'static Tables, HRESULT> {
    static TABLES: OnceLock<Result<Tables, String>> = OnceLock::new();
    static WARNED: AtomicBool = AtomicBool::new(false);
    match TABLES.get_or_init(load_bcpack_tables) {
        Ok(tables) => Ok(tables),
        Err(why) if !WARNED.swap(true, Ordering::Relaxed) => {
            tracing::warn!("dstorage: BCPack requests fail: {why}");
            Err(E_NOTIMPL)
        }
        Err(_) => {
            tracing::trace!("dstorage: BCPack request failed: no tables");
            Err(E_NOTIMPL)
        }
    }
}

/// The tables larp ships with.
fn load_bcpack_tables() -> Result<Tables, String> {
    Tables::builtin().map_err(|e| format!("the built-in BCPack tables: {e}"))
}

/// Reads `request.source`'s file for `source_size` bytes at `offset`.
///
/// The range is checked against the file's length first: a request past the
/// end fails with [`END_OF_FILE`] instead of allocating the size it asked for
/// (a title ask can be `u32::MAX`, 4 GiB) on the way to failing.
fn with_file_source<T>(request: &Request, consume: impl FnOnce(&[u8]) -> T) -> Result<T, HRESULT> {
    let size = request.source_size as usize;
    if size == 0 {
        return Ok(consume(&[]));
    }
    // SAFETY: a file object we created; the title keeps it open.
    let state = &unsafe { &*request.source.cast::<Instance<File>>() }.state;
    let file_len = retrying(request, || state.len().map_err(|error| from_win32(&error)))?;
    if request
        .offset
        .checked_add(u64::from(request.source_size))
        .is_none_or(|end| end > file_len)
    {
        return Err(END_OF_FILE);
    }
    with_plain_scratch(size, |bytes| {
        read_into(request, bytes)?;
        Ok(consume(bytes))
    })
}

/// Fills `out` (the source size) from the request's file or memory.
fn read_into(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: read");
    stats::timed(Phase::Read, || retrying(request, || read_from(request, out)))
}

/// `read`, tried again after each wait of [`AGAIN`] where the drive of the request's file
/// failed it, through the file opened anew.
fn retrying<T>(request: &Request, mut read: impl FnMut() -> Result<T, HRESULT>) -> Result<T, HRESULT> {
    let mut tries = 0;
    loop {
        let done = read();
        let Some(file) = file_of(request) else { return done };
        match done {
            Err(hr) if short_of_resources(hr) => {
                let Some(&wait) = AGAIN.get(tries) else { return Err(hr) };
                if tries == 0 {
                    tracing::warn!(
                        file = file.name(),
                        offset = request.offset,
                        hr = format_args!("{:#010x}", hr as u32),
                        "dstorage: a read refused for want of memory or the system's resources; it is tried again for a few seconds"
                    );
                }
                std::thread::sleep(wait);
                tries += 1;
            }
            Err(hr) if the_drive_failed(hr) && !file.lost.load(Ordering::Relaxed) => {
                let Some(&wait) = AGAIN.get(tries) else {
                    file.lost.store(true, Ordering::Relaxed);
                    return Err(hr);
                };
                if tries == 0 {
                    tracing::warn!(
                        file = file.name(),
                        offset = request.offset,
                        hr = format_args!("{:#010x}", hr as u32),
                        "dstorage: the drive did not answer a read; it is tried again for a few seconds"
                    );
                }
                std::thread::sleep(wait);
                file.open_again();
                tries += 1;
            }
            Ok(value) if tries > 0 => {
                tracing::warn!(file = file.name(), offset = request.offset, tries, "dstorage: the drive answered again");
                return Ok(value);
            }
            done => return done,
        }
    }
}

fn read_from(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    let start = std::time::Instant::now();
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `out.len()` bytes until completion.
        out.copy_from_slice(unsafe { std::slice::from_raw_parts(request.source.cast(), out.len()) });
        return Ok(());
    }
    // SAFETY: a file object we created; `QueuedRequest` holds a reference on
    // it until the request finishes.
    let state = &unsafe { &*request.source.cast::<Instance<File>>() }.state;
    let again = state.opened_again();
    let reader = if again.is_some() { None } else { state.reader() };
    let file = again.as_deref().or(reader.as_ref()).unwrap_or(&state.file);
    let mut done = 0;
    let read = loop {
        if done == out.len() {
            break Ok(());
        }
        match file.seek_read(&mut out[done..], request.offset + done as u64) {
            Ok(0) => break Err(END_OF_FILE),
            Ok(n) => done += n,
            Err(error) => break Err(from_win32(&error)),
        }
    };
    if let Some(reader) = reader {
        state.readers.lock().unwrap_or_else(|e| e.into_inner()).push(reader);
    }
    io_stats::note(start, done);
    read
}

/// Disk read counters: when `LARP_DSTORAGE_IO_STATS=1`, one log line every
/// 5 s while the title is reading. Default OFF; when disabled, `note()`
/// returns before any atomic and never touches the hot path. Ported from
/// bymsec/victory-rx580 c6c183a (players with the title on a hard disk saw
/// 10+ min loads and no log said how fast the disk was).
mod io_stats {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::sync::{LazyLock, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    static ON: OnceLock<bool> = OnceLock::new();
    static READS: AtomicU64 = AtomicU64::new(0);
    static BYTES: AtomicU64 = AtomicU64::new(0);
    static NANOS: AtomicU64 = AtomicU64::new(0);
    static LONGEST: AtomicU64 = AtomicU64::new(0);
    static SINCE: LazyLock<Mutex<Instant>> = LazyLock::new(|| Mutex::new(Instant::now()));
    const EVERY: Duration = Duration::from_secs(5);

    fn on() -> bool {
        *ON.get_or_init(|| larp_core::switch::on("LARP_DSTORAGE_IO_STATS"))
    }

    pub(super) fn note(start: Instant, bytes: usize) {
        if !on() {
            return;
        }
        let nanos = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        READS.fetch_add(1, Relaxed);
        BYTES.fetch_add(bytes as u64, Relaxed);
        NANOS.fetch_add(nanos, Relaxed);
        LONGEST.fetch_max(nanos, Relaxed);
        let Ok(mut since) = SINCE.try_lock() else { return };
        let span = since.elapsed();
        if span < EVERY {
            return;
        }
        *since = Instant::now();
        drop(since);
        let reads = READS.swap(0, Relaxed);
        let bytes = BYTES.swap(0, Relaxed) as f64;
        let busy = NANOS.swap(0, Relaxed) as f64;
        let longest = LONGEST.swap(0, Relaxed) as f64;
        if reads == 0 {
            return;
        }
        let secs = span.as_secs_f64();
        tracing::info!(
            "disk reads: {:.1} MB/s, {:.0} reads/s of {:.0} KB avg, {:.2} ms/read avg (longest {:.1} ms); \
             readers busy {:.0}% (summed; > 100% = parallel)",
            bytes / secs / 1e6,
            reads as f64 / secs,
            bytes / reads as f64 / 1024.0,
            busy / reads as f64 / 1e6,
            longest / 1e6,
            busy / 1e9 / secs * 100.0,
        );
    }
}

/// Runs `fill` on the destination's first `len` bytes; `fill` returns how
/// many it produced. GPU-visible destinations are host memory like the
/// rest (GPU address = CPU address), so the address is written in place.
/// `into` is where the destination lies, asked at the request's enqueue
/// ([`Command::Read`]). One inside a mip handle's transient buffer
/// (`larp_gpu::mips::read_into`) is the layer's own memory: written
/// there, with nothing announced. One that is a handle, or that runs past
/// such a buffer, is no memory to write: the request fails.
fn into_destination(
    request: &Request,
    into: Option<&Destination>,
    len: usize,
    fill: impl FnOnce(&mut [u8]) -> Result<usize, HRESULT>,
) -> Result<(), HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: into the destination");
    match into {
        Some(Destination::Title) => {}
        Some(Destination::Buffer(_)) => {
            // SAFETY: the buffer holds the request's `destination_size`
            // bytes, at least `len`, and the request's hold keeps them until
            // it has run.
            let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
            return fill(out).map(drop);
        }
        // (None: a page destination, which `execute` fails before.)
        Some(Destination::Refused) | None => return Err(E_INVALIDARG),
    }
    // Opens the guarded blocks. `fill` writes from user mode (a file read is
    // read beside first, see `execute`), so a block guarded again meanwhile
    // faults into the guard instead of failing the write.
    larp_gpu::kernel_write_begins(request.destination as usize, len);
    // SAFETY: the title's destination holds `destination_size` bytes, at
    // least `len`, and nothing else writes it until completion.
    let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
    let done = fill(out);
    // The GPU side is told the bytes changed once they are in: `fill` reads
    // the file and decodes, and told before it a submission or a texture
    // drain that began meanwhile took the destination half written, with
    // nothing to tell it again. (After a failure too: part may be written.)
    larp_gpu::kernel_wrote(request.destination as usize, len);
    done.map(drop)
}

/// Slots by the 2020 order, which the argument shapes at
/// the title's call sites match (0x18, 0x20, 0x30 and 0x40 are called).
/// Spare slots follow, as on the factory: a method a newer interface adds
/// logs its offset instead of jumping into whatever lies past the table.
static QUEUE_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<Queue> as *const (),
    release::<Queue> as *const (),
    enqueue_request as *const (), // 0x18
    enqueue_status as *const (),  // 0x20
    missing::<5> as *const (),    // 0x28 (2020: fence signal)
    submit as *const (),          // 0x30
    missing::<7> as *const (),    // 0x38 (2020: cancel by tag)
    close as *const (),           // 0x40
    missing::<9> as *const (),    // 0x48 (2020: error event)
    missing::<10> as *const (),   // 0x50 (2020: error record)
    missing::<11> as *const (),   // 0x58 (2020: queue info)
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dstorage",
        dlls: &["xcrdapi.dll"],
        exports: vec![hle_export!(DStorageGetFactory)],
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    #[test]
    fn source_errors_get_distinct_hints() {
        assert!(source_failure_hint(INVALID_DATA).is_some_and(|s| s.contains("compressed source")));
        assert!(source_failure_hint(END_OF_FILE).is_some_and(|s| s.contains("source length")));
        assert_eq!(source_failure_hint(E_INVALIDARG), None);
    }

    /// The queue's table has spare slots past the 2020 ones, each its own
    /// logging stub, so a newer method never jumps past the table.
    #[test]
    fn the_queue_table_has_room_after_its_last_method() {
        let table = &QUEUE_VTABLE.0;
        assert!(table.len() >= 16, "{} slots", table.len());
        let spares = &table[12..];
        assert!(spares.iter().all(|f| !f.is_null()));
        for (i, f) in spares.iter().enumerate() {
            assert!(!spares[..i].contains(f), "spare slot {} repeats", 12 + i);
        }
    }

    #[test]
    fn the_staging_gate_charges_plain_files_and_the_overlapping_decode_buffers() {
        let base = Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 64 << 20,
            source: std::ptr::null(), offset: 0, source_size: 8 << 20, intermediate_size: 24 << 20,
            tag: 0, name: std::ptr::null(),
        };
        let size = |options| staging_bytes(&Request { options, ..base });
        assert_eq!(size(0) * 4, STAGING);
        assert_eq!(size(MEMORY_SOURCE), 0);
        assert_eq!(size(ZLIB), 8 << 20);
        assert_eq!(size(ZLIB | 2), STAGING);
        assert_eq!(size(MEMORY_SOURCE | ZLIB | 2), 24 << 20);
    }

    #[test]
    fn staging_mb_is_clamped_to_the_documented_range() {
        assert_eq!(staging_mb(Some("16")), Some(16));
        assert_eq!(staging_mb(Some("512")), Some(512));
        assert_eq!(staging_mb(Some("15")), Some(16));
        assert_eq!(staging_mb(Some("513")), Some(512));
        assert_eq!(staging_mb(Some(" 100 ")), Some(100));
    }

    #[test]
    fn a_staging_size_past_u64_clamps_like_a_valid_huge_one() {
        // u64::MAX, 2^64, and u128::MAX: past the old parse width a value
        // used to fall through to the title's size instead of clamping.
        assert_eq!(staging_mb(Some("18446744073709551615")), Some(512));
        assert_eq!(staging_mb(Some("18446744073709551616")), Some(512));
        assert_eq!(staging_mb(Some("340282366920938463463374607431768211455")), Some(512));
        assert_eq!(staging_mb(Some("abc")), None);
        assert_eq!(staging_mb(Some("-5")), None);
        assert_eq!(staging_mb(Some("")), None);
        assert_eq!(staging_mb(None), None);
    }

    /// Workers reading one file at once each read through a handle of
    /// their own, which is kept for the next read.
    #[test]
    fn concurrent_reads_of_a_file_take_handles_of_their_own() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-readers-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let state = File {
            file: std::fs::File::open(&path).unwrap(),
            glyph_archive: false,
            archive_name: String::new(),
            readers: Mutex::new(Vec::new()),
            no_readers: AtomicBool::new(false),
            id: None,
            len: std::sync::OnceLock::new(),
            ..File::new(std::fs::File::open(&path).unwrap(), Some(false), None, false, "")
        };
        let (mut a, mut b) = (state.reader().unwrap(), state.reader().unwrap());
        let handles = [state.file.as_raw_handle(), a.as_raw_handle(), b.as_raw_handle()];
        assert!(handles[0] != handles[1] && handles[0] != handles[2] && handles[1] != handles[2]);
        // Each its own file object (a duplicated handle would share one, and
        // its reads would still wait for each other): positions are apart.
        use std::io::Seek;
        a.seek(std::io::SeekFrom::Start(9)).unwrap();
        assert_eq!(b.stream_position().unwrap(), 0);
        state.readers.lock().unwrap().extend([a, b]);

        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
            source: file.cast_const(), offset: 40, source_size: 16, intermediate_size: 0, tag: 0,
            name: std::ptr::null(),
        };
        let mut out = [0u8; 16];
        assert_eq!(read_from(&request, &mut out), Ok(()));
        assert_eq!(out[..], bytes[40..56]);
        let mut past = [0u8; 32];
        assert_eq!(read_from(&request, &mut past), Err(END_OF_FILE));
        // SAFETY: created above and not shared.
        assert_eq!(unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().len(), 2);
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }

    /// Only a drive known not to seek reads side by side: one that seeks,
    /// or one the host can't tell, keeps reading through its one handle.
    #[test]
    fn only_a_drive_known_not_to_seek_reads_side_by_side() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-seeks-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        for (seeks, side_by_side) in [(Some(false), true), (Some(true), false), (None, false)] {
            let state = File::new(std::fs::File::open(&path).unwrap(), seeks, None, false, &path.to_string_lossy());
            assert_eq!(state.reader().is_some(), side_by_side, "{seeks:?}");
            let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
            let request = Request {
                options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
                source: file.cast_const(), offset: 8, source_size: 16, intermediate_size: 0, tag: 0,
                name: std::ptr::null(),
            };
            let mut out = [0u8; 16];
            assert_eq!(read_from(&request, &mut out), Ok(()));
            assert_eq!(out[..], bytes[8..24]);
            // A reopened handle is kept for the next read; none is opened otherwise.
            // SAFETY: created above and not shared.
            let kept = unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().len();
            assert_eq!(kept, usize::from(side_by_side), "{seeks:?}");
            release::<File>(file.cast());
        }

        // The real query, through `open_file`: the file starts the way
        // `File::new` says for whatever this drive answers.
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut raw = std::ptr::null_mut();
        assert_eq!(open_file(std::ptr::null(), wide.as_ptr(), std::ptr::null(), &mut raw), 0);
        // SAFETY: just created and not shared.
        let state = &unsafe { &*raw.cast::<Instance<File>>() }.state;
        assert_eq!(
            state.no_readers.load(Ordering::Relaxed),
            !side_by_side_reads() || seek_penalty(&state.file) != Some(false)
        );
        release::<File>(raw.cast());
        std::fs::remove_file(&path).unwrap();
    }

    /// A file the host refuses to reopen (here: held without sharing)
    /// stops trying and reads through its own handle, to the end and past.
    #[test]
    fn a_file_that_cannot_be_reopened_reads_through_its_own_handle() {
        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("larp-dstorage-unshared-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let state = File { no_readers: AtomicBool::new(false), ..File::new(file, Some(false), None, false, "") };
        assert!(state.reader().is_none());
        assert!(state.no_readers.load(Ordering::Relaxed));

        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = |offset| Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
            source: file.cast_const(), offset, source_size: 16, intermediate_size: 0, tag: 0,
            name: std::ptr::null(),
        };
        for _ in 0..2 {
            let mut out = [0u8; 16];
            assert_eq!(read_from(&request(48), &mut out), Ok(()));
            assert_eq!(out[..], bytes[48..64]);
            assert_eq!(read_from(&request(56), &mut out), Err(END_OF_FILE));
        }
        // SAFETY: created above and not shared.
        assert!(unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().is_empty());
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn realtime_requests_keep_their_own_clock() {
        assert_eq!([-1, 0, 1, 2].map(|priority| Lane::new(priority, 8).class), [0, 1, 2, 3]);
        assert_eq!(Lane::new(i8::MIN, 8).class, 0);
        assert_eq!(Lane::new(i8::MAX, 8).class, 3);

        let mut lanes = Lanes {
            lanes: HashMap::new(),
            destinations: Default::default(),
            next_id: 4,
            next_seq: 4,
            staged: 0,
            staging: STAGING,
            starved: false,
            staging_wait: None,
            clock: [0; PRIORITY_CLASSES],
            now: 0,
            lane_now: [0; PRIORITY_CLASSES],
            waiting: 0,
            urgent: false,
            turns: 0,
        };
        let request = Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 1 << 20,
            source: std::ptr::null(), offset: 0, source_size: 1 << 20, intermediate_size: 0,
            tag: 0, name: std::ptr::null(),
        };
        for (id, priority) in [(1, 1), (2, 1), (3, 2)] {
            let mut lane = Lane::new(priority, 8);
            lane.reads.push_back((id, QueuedRequest::new(request), Stamp::now(), None));
            lanes.lanes.insert(id, lane);
        }

        let high = lanes.start().expect("first high-priority read starts");
        assert_eq!(high.lane, 1);
        lanes.finish(&high, Ok(()));
        let realtime = lanes.start().expect("real-time read starts before the other high queue");
        assert_eq!(realtime.lane, 3);
        lanes.finish(&realtime, Ok(()));
    }

    #[test]
    fn bounded_staging_overtakes_keep_workers_busy_and_then_drain() {
        let mut lanes = Lanes {
            lanes: HashMap::new(),
            destinations: Default::default(),
            next_id: 4,
            next_seq: 16,
            staged: 0,
            staging: STAGING,
            starved: false,
            staging_wait: None,
            // The normal class already served I/O so the large real-time read leads.
            clock: [0, 1, 0, 0],
            now: 0,
            lane_now: [0; PRIORITY_CLASSES],
            waiting: 0,
            urgent: false,
            turns: 0,
        };
        let read = |size| Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: size,
            source: std::ptr::null(), offset: 0, source_size: size, intermediate_size: 0,
            tag: 0, name: std::ptr::null(),
        };
        for (id, class) in [(1, -1), (2, 2), (3, 0)] {
            lanes.lanes.insert(id, Lane::new(class, 16));
        }
        let mut push = |id: u64, seq, size| {
            lanes.lanes.get_mut(&id).unwrap().reads.push_back((seq, QueuedRequest::new(read(size)), Stamp::now(), None));
        };
        push(1, 0, 24 << 20);
        let initial = lanes.start().expect("first read occupies staging");
        let mut push = |id: u64, seq, size| {
            lanes.lanes.get_mut(&id).unwrap().reads.push_back((seq, QueuedRequest::new(read(size)), Stamp::now(), None));
        };
        push(2, 1, 16 << 20);
        for seq in 2..(3 + MAX_STAGING_OVERTAKES as u64) {
            push(3, seq, 1 << 20);
        }
        for _ in 0..MAX_STAGING_OVERTAKES {
            let small = lanes.start().expect("short read fits");
            assert_eq!(small.lane, 3);
            lanes.finish(&small, Ok(()));
        }
        assert!(lanes.start().is_none(), "large read now owns the next available space");
        lanes.finish(&initial, Ok(()));
        let large = lanes.start().expect("large read starts after draining");
        assert_eq!(large.lane, 2);
        lanes.finish(&large, Ok(()));
        assert_eq!(lanes.start().unwrap().lane, 3);
    }

    #[test]
    fn a_panic_in_read_or_mip_completion_leaves_the_worker_usable() {
        let mut lanes = Lanes {
            lanes: HashMap::new(),
            destinations: Default::default(),
            next_id: 1,
            next_seq: 0,
            staged: 0,
            staging: STAGING,
            starved: false,
            staging_wait: None,
            clock: [0; PRIORITY_CLASSES],
            now: 0,
            lane_now: [0; PRIORITY_CLASSES],
            waiting: 0,
            urgent: false,
            turns: 0,
        };
        let request = Request {
            options: ZLIB | (1 << 1) | MEMORY_SOURCE, destination: std::ptr::null_mut(),
            _page_offset: 0, destination_size: 128, source: std::ptr::null(),
            offset: 0, source_size: 64, intermediate_size: 64, tag: 0,
            name: std::ptr::null(),
        };
        let array = status_array_for_test(4);
        let mut lane = Lane::new(0, 8);
        for index in 0..4 {
            add_ref_instance(array);
            lane.unsubmitted.push(Command::Read(QueuedRequest::new(request), Some(Destination::Title)));
            let status = Status { array, index, submitted: Stamp::now() };
            status.entry().store(E_PENDING, Ordering::Release);
            lane.unsubmitted.push(Command::Status(status));
        }
        lanes.lanes.insert(0, lane);
        lanes.submit(0);
        let first = lanes.start().unwrap();
        assert!(lanes.staged > 0);
        let scheduler = Scheduler {
            lanes: Mutex::new(lanes), work: Condvar::new(), finished: Condvar::new(),
            help: Condvar::new(),
        };

        let mut landed_ok = None;
        let mut lanes = run_job(
            &scheduler, first, |_, _| panic!("injected decoder failure"),
            |_, ok| landed_ok = Some(ok),
        );
        assert_eq!(landed_ok, Some(false));
        assert_eq!(lanes.staged, 0);
        assert!(lanes.lanes[&0].running.is_empty());
        const E_FAIL: HRESULT = 0x8000_4005u32 as i32;
        assert_eq!(status_result(array, 0), E_FAIL);
        assert!(!is_complete(array, 1));

        for (index, (result, expected)) in [(Err(END_OF_FILE), END_OF_FILE), (Ok(Served::Plain), E_FAIL)]
            .into_iter().enumerate()
        {
            let next = lanes.start().unwrap();
            drop(lanes);
            lanes = run_job(&scheduler, next, |_, _| result, |_, _| panic!("injected mip failure"));
            assert_eq!(lanes.staged, 0);
            assert!(lanes.lanes[&0].running.is_empty());
            assert_eq!(status_result(array, index as u32 + 1), expected);
        }

        let next = lanes.start().unwrap();
        drop(lanes);
        let lanes = run_job(&scheduler, next, |_, _| Ok(Served::Plain), |_, _| {});
        assert_eq!(lanes.staged, 0);
        assert!(lanes.lanes[&0].running.is_empty());
        assert_eq!(status_result(array, 3), S_OK);
        release(array);
    }

    fn queue_for_test() -> *mut Instance<Queue> {
        let desc = QueueDesc { source_type: 0, capacity: 8, priority: 0, name: std::ptr::null(), unknown: 1 };
        let mut raw = std::ptr::null_mut();
        assert_eq!(create_queue(std::ptr::null(), &desc, std::ptr::null(), &mut raw), S_OK);
        raw.cast()
    }

    fn status_array_for_test(count: u32) -> Array {
        let mut raw = std::ptr::null_mut();
        assert_eq!(create_status_array(std::ptr::null(), count, std::ptr::null(), std::ptr::null(), &mut raw), S_OK);
        raw.cast()
    }

    #[test]
    fn cancelling_a_queue_leaves_an_overlapping_running_read_protected() {
        let (a, b) = (queue_for_test(), queue_for_test());
        let mut bytes = [0u8; 96];
        let source = [1u8; 32];
        let at = bytes.as_ptr() as usize;
        let r = Request {
            options: MEMORY_SOURCE, destination: bytes.as_mut_ptr().cast(), _page_offset: 0, destination_size: 32,
            source: source.as_ptr().cast(), offset: 0, source_size: 32, intermediate_size: 0, tag: 0, name: std::ptr::null(),
        };
        enqueue_request(a, &r);
        enqueue_request(b, &r);
        enqueue_request(b, &Request { destination: bytes[64..].as_mut_ptr().cast(), ..r });
        assert!(destination_in_flight(at + 64, 32));

        let scheduler = scheduler().unwrap();
        let job = {
            let mut lanes = scheduler.lock();
            // SAFETY: the test holds its newly created queue until `release`.
            let id = unsafe { (*a).state.id };
            lanes.submit(id);
            assert!(lanes.destinations.meets(at, 32));
            let job = lanes.start().expect("the submitted read");
            assert_eq!(job.lane, id);
            job
        };
        close(b);
        assert!(!destination_in_flight(at + 64, 32));
        assert!(destination_in_flight(at + 31, 1));
        scheduler.lock().finish(&job, Err(E_INVALIDARG));
        assert!(!destination_in_flight(at, 32));
        release(a);
        release(b);
    }

    fn mip_handle_with_buffer(len: u64) -> (u64, *mut u8) {
        let handle = larp_gpu::mips::hand_out(&larp_gpu::mips::Range {
            kind: larp_gpu::mips::Kind::Whole,
            texinfo: 0x1000,
            class: 0,
            desc: [0; 14],
            first: 0,
            size: len,
            cpu_read: true,
            shifted: false,
            content: None,
        });
        let ptr = larp_gpu::mips::read_into(handle, 0, len);
        larp_gpu::mips::issued(handle);
        assert!(larp_gpu::mips::reads_pending(handle));
        assert!(matches!(
            larp_gpu::mips::destination(ptr as usize, len as usize),
            Destination::Buffer(_)
        ));
        (handle, ptr)
    }

    #[test]
    fn close_lane_releases_unsubmitted_mip_destinations() {
        let q = queue_for_test();
        let (handle, ptr) = mip_handle_with_buffer(64);
        let req = Request {
            options: MEMORY_SOURCE,
            destination: ptr.cast(),
            _page_offset: 0,
            destination_size: 64,
            source: std::ptr::null(),
            offset: 0,
            source_size: 64,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        enqueue_request(q, &req);
        close(q);

        assert!(
            !larp_gpu::mips::reads_pending(handle),
            "closing a queue with an unsubmitted mip read must land it failed"
        );
        assert!(
            matches!(larp_gpu::mips::destination(ptr as usize, 64), Destination::Title),
            "transient mip buffer must be removed after unsubmitted read is dropped"
        );
        larp_gpu::mips::release(handle);
        release(q);
    }

    #[test]
    fn close_lane_releases_submitted_unstarted_mip_destinations() {
        let q = queue_for_test();
        let (handle, ptr) = mip_handle_with_buffer(64);
        let scheduler = scheduler().unwrap();

        // Reserve 1 byte of staging while submitting a read whose staging size
        // equals `lanes.staging`, so workers cannot start it before `close(q)`
        // drains `lane.reads` (without blocking other tests' 0-staging reads).
        let source_size = {
            let mut lanes = scheduler.lock();
            lanes.staged += 1;
            u32::try_from(lanes.staging.max(1)).unwrap_or(u32::MAX)
        };

        let req = Request {
            options: 0,
            destination: ptr.cast(),
            _page_offset: 0,
            destination_size: 64,
            source: std::ptr::null(),
            offset: 0,
            source_size,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        enqueue_request(q, &req);
        {
            let mut lanes = scheduler.lock();
            // SAFETY: test holds `q` until `release(q)`.
            let q_id = unsafe { (*q).state.id };
            lanes.submit(q_id);
            assert_eq!(lanes.lanes[&q_id].reads.len(), 1);
        }

        close(q);
        {
            let mut lanes = scheduler.lock();
            lanes.staged -= 1;
            scheduler.work.notify_all();
        }

        assert!(
            !larp_gpu::mips::reads_pending(handle),
            "closing a queue with a submitted unstarted mip read must land it failed"
        );
        assert!(
            matches!(larp_gpu::mips::destination(ptr as usize, 64), Destination::Title),
            "transient mip buffer must be removed after queued read is dropped"
        );
        larp_gpu::mips::release(handle);
        release(q);
    }

    #[test]
    fn enqueue_on_closed_queue_releases_mip_destination() {
        let q = queue_for_test();
        close(q);

        let (handle, ptr) = mip_handle_with_buffer(64);
        let req = Request {
            options: MEMORY_SOURCE,
            destination: ptr.cast(),
            _page_offset: 0,
            destination_size: 64,
            source: std::ptr::null(),
            offset: 0,
            source_size: 64,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        enqueue_request(q, &req);

        assert!(
            !larp_gpu::mips::reads_pending(handle),
            "enqueueing onto an already-closed queue must land the mip destination failed"
        );
        assert!(
            matches!(larp_gpu::mips::destination(ptr as usize, 64), Destination::Title),
            "transient mip buffer must be removed when enqueue drops a read on a closed queue"
        );
        larp_gpu::mips::release(handle);
        release(q);
    }

    fn open_file_for_test(path: &std::path::Path) -> *mut Instance<File> {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut raw = std::ptr::null_mut();
        assert_eq!(open_file(std::ptr::null(), wide.as_ptr(), std::ptr::null(), &mut raw), S_OK);
        raw.cast()
    }

    #[test]
    fn file_read_completes_after_title_releases_file_handle() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-file-addref-{}", std::process::id()));
        let expected: Vec<u8> = (0..64u8).map(|b| b.wrapping_mul(3).wrapping_add(7)).collect();
        std::fs::write(&path, &expected).unwrap();

        let file = open_file_for_test(&path);
        // SAFETY: newly created file with refcount 1.
        let file_instance = unsafe { &*file };
        assert_eq!(file_instance.refs.load(Ordering::Acquire), 1);
        assert_eq!(file_instance.state.archive_name, path.file_name().unwrap().to_string_lossy());

        let q = queue_for_test();
        let array = status_array_for_test(1);
        let mut out = [0u8; 32];
        let req = Request {
            options: 0,
            destination: out.as_mut_ptr().cast(),
            _page_offset: 0,
            destination_size: out.len() as u32,
            source: file.cast(),
            offset: 16,
            source_size: out.len() as u32,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        enqueue_request(q, &req);
        // SAFETY: queue now holds a second reference on `file`.
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 2);

        // Title drops its own reference immediately after enqueueing, before Submit.
        assert_eq!(release::<File>(file), 1);

        enqueue_status(q, array, 0);
        submit(q);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !is_complete(array, 0) {
            assert!(std::time::Instant::now() < deadline, "file read did not complete in time");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        assert_eq!(status_result(array, 0), S_OK);
        assert_eq!(&out[..], &expected[16..48]);
        // `open_file` opens without `FILE_SHARE_DELETE`; immediate removal proves
        // the worker released the last `IDStorageFile` reference and closed its
        // OS handles before publishing status completion.
        std::fs::remove_file(&path).unwrap();

        release(array);
        release(q);
    }

    #[test]
    fn closing_queue_and_closed_enqueue_release_file_reference() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-file-close-{}", std::process::id()));
        std::fs::write(&path, [0x5Au8; 64]).unwrap();
        let file = open_file_for_test(&path);

        let make_req = |options: u64, source_size: u32| Request {
            options,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: source_size,
            source: file.cast(),
            offset: 0,
            source_size,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };

        // 1. Unsubmitted file read dropped by `close(q)` releases its reference.
        let q1 = queue_for_test();
        enqueue_request(q1, &make_req(0, 16));
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 2);
        close(q1);
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 1);
        release(q1);

        // 2. Submitted-but-unstarted file read dropped by `close(q)` releases its reference.
        let q2 = queue_for_test();
        let scheduler = scheduler().unwrap();
        let source_size = {
            let mut lanes = scheduler.lock();
            lanes.staged += 1;
            u32::try_from(lanes.staging.max(1)).unwrap_or(u32::MAX)
        };
        enqueue_request(q2, &make_req(0, source_size));
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 2);
        {
            let mut lanes = scheduler.lock();
            // SAFETY: test holds `q2` until `release(q2)`.
            let q_id = unsafe { (*q2).state.id };
            lanes.submit(q_id);
            assert_eq!(lanes.lanes[&q_id].reads.len(), 1);
        }
        close(q2);
        {
            let mut lanes = scheduler.lock();
            lanes.staged -= 1;
            scheduler.work.notify_all();
        }
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 1);
        release(q2);

        // 3. Enqueueing onto an already-closed queue releases its reference immediately.
        let q3 = queue_for_test();
        close(q3);
        enqueue_request(q3, &make_req(0, 16));
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 1);

        // 4. Memory-source and unsupported-option requests do not touch `file`'s refcount.
        let q4 = queue_for_test();
        enqueue_request(q4, &make_req(MEMORY_SOURCE, 16));
        enqueue_request(q4, &make_req(PAGE_DESTINATION, 16));
        enqueue_request(q4, &make_req(1 << 23, 16));
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 1);
        close(q4);
        release(q3);
        release(q4);

        assert_eq!(release::<File>(file), 0);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn reads_short_of_resources_are_tried_again_and_others_not() {
        for code in [8u32, 14, 1450, 1451, 1452, 1453, 1454, 1455] {
            assert!(short_of_resources((0x8007_0000 | code) as i32), "{code}");
        }
        for code in [5u32, 21, 1449, 1456] {
            assert!(!short_of_resources((0x8007_0000 | code) as i32), "{code}");
        }
        assert!(!short_of_resources(INVALID_DATA));
    }

    /// A failure of the drive is told from one of the request, the file is opened again by its
    /// path, and reads then go through it.
    #[test]
    fn a_file_whose_drive_came_back_is_read_through_a_new_handle() {
        for code in [433u32, 1167, 1117, 23, 21] {
            assert!(the_drive_failed((0x8007_0000 | code) as i32), "{code}");
        }
        for hr in [END_OF_FILE, INVALID_DATA, E_INVALIDARG, 0x8007_0005u32 as i32] {
            assert!(!the_drive_failed(hr), "{hr:#x}");
        }
        assert!(AGAIN.iter().sum::<Duration>() < Duration::from_secs(10));
        let path = std::env::temp_dir().join(format!("larp-dstorage-again-{}.bin", std::process::id()));
        std::fs::write(&path, b"hello").unwrap();
        let state = File::new(std::fs::File::open(&path).unwrap(), Some(false), None, false, "");
        assert_eq!(state.name(), path.file_name().unwrap().to_string_lossy());
        assert!(state.opened_again().is_none());
        state.open_again();
        let again = state.opened_again().expect("opened by its path");
        assert_ne!(again.as_raw_handle(), state.file.as_raw_handle());
        drop(again);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 4,
            source: file.cast_const(), offset: 1, source_size: 4, intermediate_size: 0, tag: 0,
            name: std::ptr::null(),
        };
        assert_eq!(with_file_source(&request, <[u8]>::to_vec).unwrap(), b"ello");
        // SAFETY: created above and not shared.
        assert!(unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().is_empty());
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }

    /// A file read whose range runs past the file's end fails with
    /// `END_OF_FILE` before the request's size is allocated.
    #[test]
    fn plain_scratch_reuses_small_reads_and_releases_large_reads() {
        with_plain_scratch(128, |bytes| bytes.fill(42));
        let ptr = with_plain_scratch(64, |bytes| bytes.as_ptr());
        assert_eq!(with_plain_scratch(96, |bytes| bytes.as_ptr()), ptr);
        with_plain_scratch(PLAIN_SCRATCH_LIMIT + 1, |bytes| {
            assert_ne!(bytes.as_ptr(), ptr);
            assert_eq!(bytes.len(), PLAIN_SCRATCH_LIMIT + 1);
        });
        with_plain_scratch(96, |outer| {
            assert_eq!(outer.as_ptr(), ptr);
            with_plain_scratch(96, |inner| assert_ne!(inner.as_ptr(), ptr));
        });
        PLAIN_FILE_SCRATCH.with_borrow(|bytes| {
            assert!(bytes.capacity() <= PLAIN_SCRATCH_LIMIT);
            assert_eq!(bytes.as_ptr(), ptr);
        });
    }

    #[test]
    fn a_past_eof_file_read_fails_without_allocating_source_size() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-eof-{}.bin", std::process::id()));
        std::fs::write(&path, b"hello").unwrap();
        let state = File::new(std::fs::File::open(&path).unwrap(), None, None, false, &path.to_string_lossy());
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = Request {
            options: 0,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: u32::MAX,
            source: file.cast_const(),
            offset: 2,
            source_size: u32::MAX,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        assert_eq!(with_file_source(&request, <[u8]>::to_vec), Err(END_OF_FILE));
        assert_eq!(with_unpacked_source(&request, 0, |bytes| Ok(bytes.len())).unwrap_err(), END_OF_FILE);
        // A range that fits is still read, and its bytes still come back.
        let in_range = Request { offset: 1, source_size: 4, ..request };
        assert_eq!(with_file_source(&in_range, <[u8]>::to_vec).unwrap(), b"ello");
        // The length was asked once and kept for the reads after.
        // SAFETY: the file object made above, still alive.
        assert_eq!(unsafe { &*file.cast_const().cast::<Instance<File>>() }.state.len.get(), Some(&5));
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }
}
