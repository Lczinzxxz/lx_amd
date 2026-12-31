//! Windows crash reports, local files only. The title process catches an unhandled exception and
//! writes a minidump and a few lines into the logs folder; the process that started it adds the run
//! log's last lines and says where the report is. It writes one too for an end no filter sees
//! (abort, fail fast, a panic).

use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use pengvin_linux::winapi::{self, EXCEPTION_POINTERS};

use crate::run::Reporter;

const KEPT: usize = 5;
const TAIL_BYTES: u64 = 64 << 10;
const TAIL_LINES: usize = 80;
const WRITE_MS: u32 = 30_000;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
const THREAD_QUERY_LIMITED_INFORMATION: u32 = 0x0800;
/// Indirectly referenced memory, unloaded modules, thread times. No data segments or heap: the
/// title's memory is gigabytes.
const DUMP_TYPE: u32 = 0x0040 | 0x0020 | 0x1000;
const STATUS_CONTROL_C_EXIT: i32 = 0xC000_013A_u32 as i32;

/// `MINIDUMP_EXCEPTION_INFORMATION`, which `minidumpapiset.h` packs to four bytes.
#[repr(C, packed(4))]
struct DumpException {
    thread: u32,
    pointers: *mut EXCEPTION_POINTERS,
    client_pointers: i32,
}

type Filter = unsafe extern "system" fn(*mut EXCEPTION_POINTERS) -> i32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetUnhandledExceptionFilter(filter: Option<Filter>) -> Option<Filter>;
    fn CreateEventW(attributes: *const c_void, manual: i32, set: i32, name: *const u16) -> *mut c_void;
    fn SetEvent(event: *mut c_void) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    fn OpenThread(access: u32, inherit: i32, tid: u32) -> *mut c_void;
    fn GetThreadDescription(thread: *mut c_void, name: *mut *mut u16) -> i32;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn K32GetMappedFileNameW(process: *mut c_void, at: *const c_void, name: *mut u16, len: u32) -> u32;
}

#[link(name = "dbghelp")]
unsafe extern "system" {
    fn MiniDumpWriteDump(
        process: *mut c_void,
        pid: u32,
        file: *mut c_void,
        kind: u32,
        exception: *const DumpException,
        user: *const c_void,
        callback: *const c_void,
    ) -> i32;
}

static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static POINTERS: AtomicPtr<EXCEPTION_POINTERS> = AtomicPtr::new(std::ptr::null_mut());
static THREAD: AtomicU32 = AtomicU32::new(0);
static ASKED: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicUsize = AtomicUsize::new(0);

fn event(of: &AtomicUsize) -> *mut c_void {
    of.load(Ordering::Acquire) as *mut c_void
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// In the title process. The writer is a thread of its own, made now: making one during a crash can
/// hang, and a thread that overflowed its stack has no room to write.
pub fn install(logs: &Path) {
    if FOLDER.set(logs.to_owned()).is_err() {
        return;
    }
    // SAFETY: unnamed events, manual reset, not set.
    let (asked, done) = unsafe {
        (
            CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()),
            CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()),
        )
    };
    if asked.is_null() || done.is_null() {
        tracing::warn!("crash reports unavailable: {}", std::io::Error::last_os_error());
        return;
    }
    ASKED.store(asked as usize, Ordering::Release);
    DONE.store(done as usize, Ordering::Release);
    let writer = std::thread::Builder::new().name("pengvin-crash".into()).spawn(|| {
        // SAFETY: the events live as long as the process.
        unsafe { WaitForSingleObject(event(&ASKED), u32::MAX) };
        write();
        // SAFETY: as above.
        unsafe { SetEvent(event(&DONE)) };
    });
    match writer {
        // SAFETY: the filter has the signature Windows calls and lives as long as the process.
        Ok(_) => unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        },
        Err(error) => tracing::warn!(%error, "crash reports unavailable"),
    }
}

/// No allocation and no lock here: the writer does the work while the faulting thread waits.
unsafe extern "system" fn filter(info: *mut EXCEPTION_POINTERS) -> i32 {
    if POINTERS
        .compare_exchange(std::ptr::null_mut(), info, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        // SAFETY: the events were made before the filter was installed.
        unsafe {
            THREAD.store(winapi::GetCurrentThreadId(), Ordering::Release);
            SetEvent(event(&ASKED));
        }
    }
    // A second thread that faults waits too, so the process does not end under the writer.
    // SAFETY: as above.
    unsafe { WaitForSingleObject(event(&DONE), WRITE_MS) };
    EXCEPTION_CONTINUE_SEARCH
}

fn thread_name(tid: u32) -> String {
    // SAFETY: the handle and the returned string are released here.
    unsafe {
        let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        if thread.is_null() {
            return String::new();
        }
        let mut wide = std::ptr::null_mut::<u16>();
        let mut name = String::new();
        if GetThreadDescription(thread, &mut wide) >= 0 && !wide.is_null() {
            let mut len = 0;
            while len < 256 && *wide.add(len) != 0 {
                len += 1;
            }
            name = String::from_utf16_lossy(std::slice::from_raw_parts(wide, len));
            LocalFree(wide.cast());
        }
        CloseHandle(thread);
        name
    }
}

fn image_size(base: u64) -> u64 {
    let word = |at: u64| {
        let mut bytes = [0u8; 4];
        pengvin_linux::fault::read(at as usize, &mut bytes).then(|| u32::from_le_bytes(bytes))
    };
    word(base + 0x3c)
        .and_then(|header| word(base + u64::from(header) + 0x50))
        .map_or(0, u64::from)
}

/// `module+offset` of an address, without the loader lock the faulting thread may hold.
fn place(at: usize) -> String {
    let address = at as u64;
    for (base, name) in pengvin_linux::crash::external::images() {
        if address >= base && address - base < image_size(base) {
            return format!("{name}+{:#x}", address - base);
        }
    }
    let mut region = winapi::MEMORY_BASIC_INFORMATION::default();
    // SAFETY: only asks about the address.
    if unsafe { winapi::VirtualQuery(at as *const _, &mut region, size_of_val(&region)) } == 0 {
        return "unmapped".to_owned();
    }
    let base = region.AllocationBase as usize;
    let mut name = [0u16; 512];
    // SAFETY: the buffer's length is passed in characters.
    let len = unsafe {
        K32GetMappedFileNameW(
            winapi::GetCurrentProcess().cast(),
            at as *const c_void,
            name.as_mut_ptr(),
            name.len() as u32,
        )
    } as usize;
    let full = String::from_utf16_lossy(&name[..len.min(name.len())]);
    match full.rsplit('\\').next().filter(|name| !name.is_empty()) {
        Some(name) => format!("{name}+{:#x}", at.wrapping_sub(base)),
        None => format!("memory with no file (generated code?) at {base:#x}+{:#x}", at.wrapping_sub(base)),
    }
}

/// On the writer thread. The short text goes first, so it is there if the rest fails.
fn write() {
    let info = POINTERS.load(Ordering::Acquire);
    let tid = THREAD.load(Ordering::Acquire);
    let Some(folder) = FOLDER.get() else { return };
    if info.is_null() {
        return;
    }
    // With `dev.marks`: the title stops itself soon after the card hangs, before the driver can say why.
    pengvin_gpu::d3d12x::marks::wait_for_loss(std::time::Duration::from_secs(15));
    let pid = std::process::id();
    let text = folder.join(format!("crash-{pid}-{}.txt", seconds()));
    let Ok(mut out) = File::create(&text) else { return };
    // SAFETY: Windows' pointers stay valid while the faulting thread waits in the filter.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
    let at = record.ExceptionAddress as usize;
    let _ = writeln!(out, "WingVIn crash, revision {}", crate::revision::COMMIT);
    let _ = writeln!(out, "exception {:#010x} at {at:#x}", record.ExceptionCode);
    // EXCEPTION_ACCESS_VIOLATION and EXCEPTION_IN_PAGE_ERROR say what was done where.
    if matches!(record.ExceptionCode, 0xC000_0005 | 0xC000_0006) && record.NumberParameters >= 2 {
        let what = match record.ExceptionInformation[0] {
            1 => "writing",
            8 => "executing",
            _ => "reading",
        };
        let _ = writeln!(out, "{what} {:#x}", record.ExceptionInformation[1]);
    }
    let _ = writeln!(out, "thread {tid} \"{}\"", thread_name(tid));
    let _ = writeln!(out, "rip {:#x} rsp {:#x}", context.Rip, context.Rsp);
    let _ = out.flush();
    let _ = writeln!(out, "module {}", place(at));
    let _ = out.flush();
    let dumped = File::create(text.with_extension("dmp")).and_then(|dump| {
        let exception = DumpException { thread: tid, pointers: info, client_pointers: 0 };
        // SAFETY: this process, a file open for writing, and the exception's live pointers.
        let ok = unsafe {
            MiniDumpWriteDump(
                winapi::GetCurrentProcess().cast(),
                pid,
                dump.as_raw_handle().cast(),
                DUMP_TYPE,
                &exception,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    });
    if let Err(error) = dumped {
        let _ = writeln!(out, "no minidump: {error}");
    }
    let _ = out.sync_all();
    eprintln!("WingVIn: the title crashed; report in {}", text.display());
    crate::logging::flush();
}

fn reports(logs: &Path) -> Vec<(SystemTime, PathBuf)> {
    let mut found: Vec<_> = std::fs::read_dir(logs)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("crash-") && name.ends_with(".txt")
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found
}

fn tail(log: &Path) -> std::io::Result<String> {
    let mut file = File::open(log)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    Ok(lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n"))
}

/// In the process that started the title, once it has ended.
pub fn collect(logs: &Path, pid: u32, code: i32, log: &Path, reporter: &Reporter) {
    let started = std::fs::metadata(log).and_then(|meta| meta.created()).unwrap_or(UNIX_EPOCH);
    let own = format!("crash-{pid}-");
    let written = reports(logs).into_iter().find(|(at, path)| {
        *at >= started && path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&own))
    });
    let report = match written {
        Some((_, path)) => path,
        // An NTSTATUS, the CRT's abort or a Rust panic. The title's own exit codes are small.
        None if (code < 0 && code != STATUS_CONTROL_C_EXIT) || code == 3 || code == 101 => {
            let path = logs.join(format!("{own}{}.txt", seconds()));
            let head = format!(
                "WingVIn crash, revision {}\nThe title ended with code {code:#010x} and wrote no report of its own.\n",
                crate::revision::COMMIT
            );
            if let Err(error) = std::fs::write(&path, head) {
                tracing::warn!(%error, "could not write the crash report");
                return;
            }
            path
        }
        None => return,
    };
    let added = std::fs::OpenOptions::new().append(true).open(&report).and_then(|mut out| {
        writeln!(out, "\nexit code {code:#010x}\nlog {}\nlast lines:\n{}", log.display(), tail(log)?)
    });
    if let Err(error) = added {
        tracing::warn!(%error, "could not add the log to the crash report");
    }
    let dump = report.with_extension("dmp");
    let beside = if dump.is_file() { " (with a .dmp beside it)" } else { "" };
    reporter.note(&format!("The title crashed. Report: {}{beside}", report.display()));
    for (_, old) in reports(logs).into_iter().skip(KEPT) {
        let _ = std::fs::remove_file(old.with_extension("dmp"));
        let _ = std::fs::remove_file(old);
    }
}
