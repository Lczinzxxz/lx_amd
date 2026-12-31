use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use pengvin_core::diagnostics::FileFault;
use pengvin_loader::detour;
use pengvin_loader::registers::{R8, R9, R13, R14, R15, RAX, RBX, RCX, RDX, RSI, RSP};
use pengvin_win32::fs::{self, HANDLE};

use crate::frame_rate::Patched;
use crate::resolution::{Site, matches};

const LOAD_INDEX: Site = Site {
    at: 0xfc_2490,
    what: "the archive index loader",
    bytes: &[
        0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x30, 0x48, 0x89, 0xd6, 0x48, 0x89, 0xcb, 0xb9, 0x80,
        0x00, 0x00, 0x00, 0xba, 0x08, 0x00, 0x00, 0x00, 0x4d, 0x89, 0xce, 0x44, 0x89, 0xc5,
    ],
};
const LOAD_INDEX_DISPLACED: usize = 6;
const OPEN_ARCHIVE: Site = Site {
    at: 0xfc_21c0,
    what: "the archive opener",
    bytes: &[
        0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28, 0x4c, 0x89, 0xc3, 0x49, 0x89, 0xd6, 0x48, 0x89, 0xce,
        0x4d, 0x85, 0xc0, 0x74, 0x08, 0x81, 0x3b, 0x39, 0x46, 0x50, 0x52,
    ],
};
const PACK_OPENS: Site = Site {
    at: 0x1d4_cccd,
    what: "a pack's call of the archive opener",
    bytes: &[0xe8, 0xee, 0x54, 0x27, 0xff],
};
const MOUNT_PACK: Site = Site {
    at: 0x1d4_c980,
    what: "the pack mounter",
    bytes: &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x98, 0x00, 0x00,
        0x00, 0x48, 0x85, 0xd2, 0x0f, 0x84, 0x2e, 0x09, 0x00, 0x00, 0x48, 0x8b, 0x02, 0x48,
    ],
};
const MOUNT_PACK_DISPLACED: usize = 6;
const QUEUES_INDEX: Site = Site {
    at: 0x11a_8b03,
    what: "the batch's read of an archive index",
    bytes: &[
        0x48, 0x89, 0x46, 0x18, 0x49, 0x89, 0xc0, 0x45, 0x31, 0xc9, 0x48, 0x8b, 0x56, 0x08, 0x48,
        0x8b, 0x4a, 0x18, 0x48, 0x8b, 0x52, 0x20, 0x48, 0x89, 0x7c, 0x24, 0x20, 0xe8, 0x8d, 0xb6,
        0xfe, 0xfe,
    ],
};
const QUEUES_INDEX_CALL: usize = 27;
const QUEUE_READ: usize = 0x19_41b0;
const CHECKS_INDEX: Site = Site {
    at: 0xfa_87f9,
    what: "the batch job's check of an archive index",
    bytes: &[
        0xe8, 0xc2, 0x26, 0x8d, 0xff, 0x48, 0x8b, 0x56, 0x08, 0x48, 0x89, 0xf9, 0xe8, 0xf6, 0x39,
        0x94, 0xff,
    ],
};
const CHECKS_INDEX_CALL: usize = 12;
const SET_TABLES: usize = 0x87_aec0;
const CHECK_INDEX: usize = 0x8e_c200;

const ARCHIVE_HANDLE: usize = 0x18;
const ARCHIVE_OFFSET: usize = 0x20;
const ARCHIVE_PATH: usize = 0x38;
const ENTRY_MOUNT: usize = 0x70;
const ENTRY_PATH: usize = 0x80;
const TEXT_KIND: usize = 0xf;
const TABLES_INDEX: usize = 8;
const LARGEST_INDEX: usize = 64 << 20;
/// `int3` in `+0x4ffd520` reached when an uncompressed DirectStorage read (`r13 + min(r14, 128 MiB)`)
/// passes the file size recorded in `[r15+0x8]`.
const READ_PAST_END: usize = 0x4ff_d8b8;

pub struct ReadPastEnd {
    pub record: usize,
    pub offset: u64,
    pub size: u64,
}

pub fn read_past_end(module: &str, offset: usize, gpr: &[u64; 16]) -> Option<ReadPastEnd> {
    if offset != READ_PAST_END || !module.eq_ignore_ascii_case("game_scarlett_master.exe") {
        return None;
    }
    Some(ReadPastEnd {
        record: gpr[R15] as usize,
        offset: gpr[R13],
        size: gpr[R14],
    })
}

pub fn exhausted_chunks(module: &str, offset: usize, gpr: &[u64; 16]) -> Option<(usize, String)> {
    if offset != 0x51d_251e || !module.eq_ignore_ascii_case("game_scarlett_master.exe") {
        return None;
    }
    fn word(address: usize) -> Option<u64> {
        let mut bytes = [0; 8];
        pengvin_linux::fault::read(address, &mut bytes).then(|| u64::from_le_bytes(bytes))
    }
    let stack = gpr[RSP] as usize;
    let base = word(stack)?.checked_sub(0x51d_2448)?;
    if word(stack.checked_add(0x30)?)?.checked_sub(base)? != 0x19_41d9
        || gpr[R8] != gpr[R14]
        || gpr[RDX] != gpr[R9]
    {
        return None;
    }
    let record = gpr[R8] as usize;
    let offset = gpr[RBX];
    let size = gpr[RSI];
    let left = gpr[RCX];
    let counted = gpr[RAX];
    let mut note = format!("read {offset:#x}+{size:#x}: {left:#x} bytes left, chunks counted: {counted}");
    let bounds = || {
        let table = word(record.checked_add(0x20)?)?;
        let entries = word(record.checked_add(0x28)?)? as u32;
        let last = table.checked_add(u64::from(entries.checked_sub(1)?) * 8)?;
        if last != gpr[RDX] || counted >= u64::from(entries) {
            return None;
        }
        let page = |at| word(at).map(|v| (v >> 30) & 0x3f_ffff);
        let first = page(table as usize)?;
        let start = page((last - counted * 8) as usize)?;
        let end = page(last as usize)?;
        Some(format!(", {entries} entries, pages {first:#x}..{end:#x}, selected {start:#x}"))
    };
    note.push_str(&bounds().unwrap_or_else(|| ", chunk bounds unavailable".to_owned()));
    Some((record, note))
}

type LoadIndex = unsafe extern "win64" fn(usize, *mut usize, u32, usize, usize, u8, u8) -> *mut usize;
type OpenArchive = unsafe extern "win64" fn(*mut usize, *const c_char, usize) -> *mut usize;
type MountPack = unsafe extern "win64" fn(usize, usize, usize) -> u8;
type QueueRead = unsafe extern "win64" fn(usize, u64, usize, usize, usize) -> usize;
type SetTables = unsafe extern "win64" fn(usize, u32, usize, usize);
type CheckIndex = unsafe extern "win64" fn(usize, usize) -> u8;

pub struct Host {
    pub refused: fn(HANDLE, &str, &mut dyn FnMut() -> bool),
    pub batch_refused: fn(HANDLE, &str, Option<(u64, usize)>, &mut dyn FnMut(&[u8]) -> bool),
    pub unopened: fn(&str, FileFault),
    pub pack_refused: fn(Option<&str>, Option<&str>, u32),
    pub note: fn(String),
}

static LOAD: AtomicUsize = AtomicUsize::new(0);
static OPEN: AtomicUsize = AtomicUsize::new(0);
static MOUNT: AtomicUsize = AtomicUsize::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);
static QUEUED: Mutex<Vec<(usize, usize, u64, usize)>> = Mutex::new(Vec::new());
static HOST: OnceLock<Host> = OnceLock::new();

fn leaf(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

unsafe fn sso_string(text: usize) -> String {
    let inline = unsafe { *((text + TEXT_KIND) as *const i8) } < 0;
    let start = if inline { text as *const c_char } else { unsafe { *(text as *const *const c_char) } };
    if start.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(start) }.to_string_lossy().into_owned()
}

unsafe fn archive_path(archive: usize) -> String {
    unsafe { sso_string(archive + ARCHIVE_PATH) }
}

unsafe fn entry_kind(entry: usize) -> u32 {
    let vtable = unsafe { *(entry as *const *const usize) };
    if vtable.is_null() {
        return 0;
    }
    let query: unsafe extern "win64" fn(usize, *mut u32) = unsafe { std::mem::transmute(*vtable.add(1)) };
    let mut kind = 0u32;
    unsafe { query(entry, &mut kind) };
    kind
}

fn has_pack_strings(kind: u32) -> bool {
    matches!(kind, 0x9c58_a181 | 0x04a8_a809 | 0xc87b_3ffd | 0xf091_1813)
}

unsafe extern "win64" fn load_index(
    archive: usize,
    out: *mut usize,
    kind: u32,
    held: usize,
    header: usize,
    kept: u8,
    shared: u8,
) -> *mut usize {
    let original = unsafe { std::mem::transmute::<usize, LoadIndex>(LOAD.load(Ordering::Acquire)) };
    let mut loaded = unsafe { original(archive, out, kind, held, header, kept, shared) };
    if held == 0
        && unsafe { *out } == 0
        && let Some(host) = HOST.get()
    {
        let handle = unsafe { *((archive + ARCHIVE_HANDLE) as *const HANDLE) };
        (host.refused)(handle, leaf(&unsafe { archive_path(archive) }), &mut || {
            loaded = unsafe { original(archive, out, kind, held, 0, kept, shared) };
            unsafe { *out != 0 }
        });
    }
    loaded
}

unsafe extern "win64" fn open_pack(out: *mut usize, path: *const c_char, header: usize) -> *mut usize {
    let original = unsafe { std::mem::transmute::<usize, OpenArchive>(OPEN.load(Ordering::Acquire)) };
    let opened = unsafe { original(out, path, header) };
    if unsafe { *out } == 0
        && !path.is_null()
        && let Some(host) = HOST.get()
    {
        let denied = fs::last_error() == fs::ERROR_ACCESS_DENIED;
        let path = unsafe { CStr::from_ptr(path) }.to_string_lossy();
        (host.unopened)(leaf(&path), if denied { FileFault::Unreadable } else { FileFault::Missing });
    }
    opened
}

unsafe extern "win64" fn mount_pack(this: usize, entry: usize, context: usize) -> u8 {
    let original = unsafe { std::mem::transmute::<usize, MountPack>(MOUNT.load(Ordering::Acquire)) };
    let ok = unsafe { original(this, entry, context) };
    if ok == 0
        && let Some(host) = HOST.get()
    {
        if entry == 0 {
            (host.pack_refused)(None, None, 0);
        } else {
            let kind = unsafe { entry_kind(entry) };
            if has_pack_strings(kind) {
                let path = unsafe { sso_string(entry + ENTRY_PATH) };
                let mount = unsafe { sso_string(entry + ENTRY_MOUNT) };
                let path = (!path.is_empty()).then_some(path.as_str());
                let mount = (!mount.is_empty()).then_some(mount.as_str());
                (host.pack_refused)(path, mount, kind);
            } else {
                (host.pack_refused)(None, None, kind);
            }
        }
    }
    ok
}

unsafe extern "win64" fn queue_index(
    file: usize,
    offset: u64,
    index: usize,
    more: usize,
    size: usize,
) -> usize {
    {
        let mut queued = QUEUED.lock().unwrap_or_else(|e| e.into_inner());
        queued.retain(|read| read.0 != index);
        if index != 0 && (1..=LARGEST_INDEX).contains(&size) {
            queued.push((index, file, offset, size));
        }
    }
    let base = BASE.load(Ordering::Acquire);
    let queue = unsafe { std::mem::transmute::<usize, QueueRead>(base + QUEUE_READ) };
    unsafe { queue(file, offset, index, more, size) }
}

unsafe extern "win64" fn check_index(tables: usize, archive: usize) -> u8 {
    let base = BASE.load(Ordering::Acquire);
    let check = unsafe { std::mem::transmute::<usize, CheckIndex>(base + CHECK_INDEX) };
    let index = unsafe { *((tables + TABLES_INDEX) as *const usize) };
    let handle = unsafe { *((archive + ARCHIVE_HANDLE) as *const HANDLE) };
    let place = unsafe { *((archive + ARCHIVE_OFFSET) as *const u64) };
    let read = {
        let mut queued = QUEUED.lock().unwrap_or_else(|e| e.into_inner());
        let at = queued.iter().position(|read| read.0 == index);
        at.map(|at| queued.swap_remove(at))
    };
    let mut good = unsafe { check(tables, archive) };
    if good != 0 {
        return good;
    }
    let Some(host) = HOST.get() else { return good };
    let at = read
        .filter(|&(_, file, offset, _)| (file, offset) == (handle as usize, place))
        .map(|(_, _, offset, size)| (offset, size));
    (host.batch_refused)(
        handle,
        &unsafe { archive_path(archive) },
        at,
        &mut |fresh| {
            if at.is_none_or(|(_, size)| size != fresh.len()) {
                return false;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(fresh.as_ptr(), index as *mut u8, fresh.len());
                std::mem::transmute::<usize, SetTables>(base + SET_TABLES)(tables, 0, index, 0);
                good = check(tables, archive);
            }
            good != 0
        },
    );
    good
}

pub unsafe fn install(base: usize, size: usize, host: Host) {
    for site in [&LOAD_INDEX, &OPEN_ARCHIVE, &PACK_OPENS, &MOUNT_PACK] {
        if unsafe { matches(base, size, site) } != Patched::Done {
            let message = format!("archives: {} bytes are not the ones expected (another build?)", site.what);
            tracing::warn!(what = site.what, "{message}");
            (host.note)(message);
            return;
        }
    }
    let _ = HOST.set(host);
    OPEN.store(base + OPEN_ARCHIVE.at, Ordering::Release);
    BASE.store(base, Ordering::Release);
    let load = load_index as *const () as usize;
    let open = open_pack as *const () as usize;
    let mount = mount_pack as *const () as usize;
    let placed = unsafe {
        detour::detour(base + LOAD_INDEX.at, &LOAD_INDEX.bytes[..LOAD_INDEX_DISPLACED], &[], load, &LOAD)
            .and_then(|()| detour::call_site(base + PACK_OPENS.at, PACK_OPENS.bytes.first_chunk().unwrap(), open))
            .and_then(|()| {
                detour::detour(base + MOUNT_PACK.at, &MOUNT_PACK.bytes[..MOUNT_PACK_DISPLACED], &[], mount, &MOUNT)
            })
    };
    if let Err(error) = placed {
        let message = format!("archives: failed to install archive hooks ({error})");
        tracing::warn!(%error, "{message}");
        if let Some(host) = HOST.get() {
            (host.note)(message);
        }
    }
    let sites = [
        (
            &CHECKS_INDEX,
            CHECKS_INDEX_CALL,
            check_index as *const () as usize,
        ),
        (
            &QUEUES_INDEX,
            QUEUES_INDEX_CALL,
            queue_index as *const () as usize,
        ),
    ];
    let watched = if sites
        .iter()
        .any(|(site, _, _)| unsafe { matches(base, size, site) } != Patched::Done)
    {
        Err("bytes are not the ones expected (another build?)".to_owned())
    } else {
        sites.iter().try_for_each(|&(site, call, hook)| {
            let old = site.bytes[call..].first_chunk().unwrap();
            unsafe { detour::call_site(base + site.at + call, old, hook) }
                .map_err(|error| format!("{} is not watched ({error})", site.what))
        })
    };
    if let Err(why) = watched {
        let message =
            format!("archives: an index the title refuses in a batch is not read again: {why}");
        tracing::warn!("{message}");
        if let Some(host) = HOST.get() {
            (host.note)(message);
        }
    }
}
