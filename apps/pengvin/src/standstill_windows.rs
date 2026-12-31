//! Where every thread of a game that stands still is, written into the run's log by the process that started it: from
//! inside, one of the threads that stand could hold what the writing needs. Names of modules and offsets only, no memory.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, Ordering};

const MOST: u32 = 3;
const STACK: usize = 12 << 10;
const FRAMES: usize = 14;
const CONTEXT_CONTROL: u32 = 0x10_0001;
const SNAP_THREADS: u32 = 4;
const PROCESS: u32 = 0x0010 | 0x0400;
const THREAD: u32 = 0x0002 | 0x0008 | 0x0040;
const MEM_IMAGE: u32 = 0x100_0000;
const EXECUTABLE: u32 = 0xf0;

type Handle = *mut c_void;

#[repr(C)]
struct ThreadEntry {
    size: u32,
    usage: u32,
    thread: u32,
    process: u32,
    priority: i32,
    delta: i32,
    flags: u32,
}

/// Windows' `CONTEXT`, of which only three fields are used.
#[repr(C, align(16))]
struct Context([u64; 154]);

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Region {
    base: usize,
    allocation: usize,
    allocated_as: u32,
    partition: u32,
    size: usize,
    state: u32,
    protect: u32,
    kind: u32,
    _pad: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> Handle;
    fn Thread32First(snapshot: Handle, entry: *mut ThreadEntry) -> i32;
    fn Thread32Next(snapshot: Handle, entry: *mut ThreadEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, process: u32) -> Handle;
    fn OpenThread(access: u32, inherit: i32, thread: u32) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn SuspendThread(thread: Handle) -> u32;
    fn ResumeThread(thread: Handle) -> u32;
    fn GetThreadContext(thread: Handle, context: *mut Context) -> i32;
    fn GetThreadTimes(thread: Handle, made: *mut u64, ended: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    fn GetThreadDescription(thread: Handle, name: *mut *mut u16) -> i32;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn ReadProcessMemory(process: Handle, at: *const c_void, to: *mut c_void, len: usize, read: *mut usize) -> i32;
    fn VirtualQueryEx(process: Handle, at: *const c_void, region: *mut Region, len: usize) -> usize;
    fn K32GetMappedFileNameW(process: Handle, at: *const c_void, name: *mut u16, len: u32) -> u32;
}

struct Owned(Handle);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: opened here, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

struct Process {
    handle: Owned,
    regions: BTreeMap<usize, Region>,
    names: BTreeMap<usize, String>,
}

impl Process {
    fn read(&self, at: usize, to: &mut [u8]) -> usize {
        let mut read = 0;
        // SAFETY: `to` holds its length; an address that is not there makes the call fail.
        unsafe { ReadProcessMemory(self.handle.0, at as *const c_void, to.as_mut_ptr().cast(), to.len(), &mut read) };
        read
    }

    fn region(&mut self, at: usize) -> Option<Region> {
        if let Some((_, region)) = self.regions.range(..=at).next_back()
            && at - region.base < region.size
        {
            return Some(*region);
        }
        let mut region = Region::default();
        // SAFETY: the answer has the size given.
        let got = unsafe { VirtualQueryEx(self.handle.0, at as *const c_void, &mut region, size_of::<Region>()) };
        if got == 0 || region.size == 0 {
            return None;
        }
        self.regions.insert(region.base, region);
        Some(region)
    }

    /// `module+offset` of code at `at`; `None` where there is none.
    fn place(&mut self, at: usize) -> Option<String> {
        let region = self.region(at).filter(|region| region.protect & EXECUTABLE != 0)?;
        let handle = self.handle.0;
        let name = self.names.entry(region.allocation).or_insert_with(|| {
            let mut name = [0u16; 512];
            let len = if region.kind == MEM_IMAGE {
                // SAFETY: the buffer has the length given.
                unsafe { K32GetMappedFileNameW(handle, at as *const c_void, name.as_mut_ptr(), name.len() as u32) }
            } else {
                0
            };
            let name = String::from_utf16_lossy(&name[..len as usize]);
            // Without its folder, which can have the player's name in it.
            match name.rsplit('\\').next() {
                Some(file) if !file.is_empty() => file.to_owned(),
                _ => format!("{:#x}", region.allocation),
            }
        });
        Some(format!("{name}+{:#x}", at - region.allocation))
    }

    /// Whether a call ends right before `at`, so that it can be a return address.
    fn after_call(&self, at: usize) -> bool {
        let mut code = [0u8; 7];
        if self.read(at.wrapping_sub(7), &mut code) != code.len() {
            return false;
        }
        code[2] == 0xe8 || [0, 1, 3, 4, 5].iter().any(|&k| code[k] == 0xff && code[k + 1] >> 3 & 7 == 2)
    }

    /// The code a thread is in and what its stack says it came from. Stale addresses can be among them.
    fn chain(&mut self, rip: usize, stack: &[u8]) -> String {
        let mut chain = self.place(rip).unwrap_or_else(|| format!("{rip:#x}"));
        let mut found = 0;
        for word in stack.chunks_exact(8) {
            let at = usize::from_le_bytes(word.try_into().unwrap());
            if !(0x1_0000..1 << 47).contains(&at) || self.region(at).is_none_or(|region| region.protect & EXECUTABLE == 0) || !self.after_call(at) {
                continue;
            }
            if let Some(place) = self.place(at) {
                let _ = write!(chain, " < {place}");
                found += 1;
            }
            if found == FRAMES {
                break;
            }
        }
        chain
    }
}

fn threads(process: u32) -> Vec<u32> {
    // SAFETY: a snapshot of the system's threads, read with an entry of the size it says.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(SNAP_THREADS, 0);
        if snapshot as isize == -1 {
            return Vec::new();
        }
        let snapshot = Owned(snapshot);
        let mut entry = ThreadEntry { size: size_of::<ThreadEntry>() as u32, usage: 0, thread: 0, process: 0, priority: 0, delta: 0, flags: 0 };
        let mut found = Vec::new();
        let mut more = Thread32First(snapshot.0, &mut entry);
        while more != 0 {
            if entry.process == process {
                found.push(entry.thread);
            }
            more = Thread32Next(snapshot.0, &mut entry);
        }
        found
    }
}

/// The processor time a thread has used, in 100 ns.
fn used(thread: Handle) -> u64 {
    let (mut made, mut ended, mut kernel, mut user) = (0, 0, 0, 0);
    // SAFETY: four 64-bit times.
    unsafe { GetThreadTimes(thread, &mut made, &mut ended, &mut kernel, &mut user) };
    kernel + user
}

fn name(thread: Handle) -> String {
    let mut name = std::ptr::null_mut::<u16>();
    // SAFETY: Windows gives a string that ends with a zero, to be freed by the caller.
    unsafe {
        if GetThreadDescription(thread, &mut name) < 0 || name.is_null() {
            return String::new();
        }
        let len = (0..256).take_while(|&k| *name.add(k) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        LocalFree(name.cast());
        text
    }
}

fn stands(thread: Handle, process: &Process) -> Option<(usize, Vec<u8>)> {
    let mut context = Box::new(Context([0; 154]));
    let mut stack = vec![0u8; STACK];
    // ContextFlags is at 0x30.
    context.0[6] = u64::from(CONTEXT_CONTROL);
    // SAFETY: the thread is held only while its registers and the top of its stack are copied.
    unsafe {
        if SuspendThread(thread) == u32::MAX {
            return None;
        }
        let ok = GetThreadContext(thread, &mut *context) != 0;
        // Rsp is at 0x98, Rip at 0xf8.
        let (rsp, rip) = (context.0[0x98 / 8] as usize, context.0[0xf8 / 8] as usize);
        let mut len = 0;
        if ok {
            // The stack may end before the buffer does.
            len = [STACK, 4 << 10, 1 << 10, 256].into_iter().map(|want| process.read(rsp, &mut stack[..want])).find(|&got| got != 0).unwrap_or(0);
        }
        ResumeThread(thread);
        stack.truncate(len);
        ok.then_some((rip, stack))
    }
}

/// `None` once a run has had its share, or where Windows gives no access.
pub fn report(process: u32, ms: u64) -> Option<String> {
    static TOLD: AtomicU32 = AtomicU32::new(0);
    if TOLD.fetch_add(1, Ordering::Relaxed) >= MOST {
        return None;
    }
    // SAFETY: reading rights on the process this one started.
    let handle = unsafe { OpenProcess(PROCESS, 0, process) };
    if handle.is_null() {
        return None;
    }
    let mut process_ = Process { handle: Owned(handle), regions: BTreeMap::new(), names: BTreeMap::new() };
    let opened: Vec<(u32, Owned, u64)> = threads(process)
        .into_iter()
        .filter_map(|id| {
            // SAFETY: a thread of that process.
            let thread = unsafe { OpenThread(THREAD, 0, id) };
            (!thread.is_null()).then(|| (id, Owned(thread), used(thread)))
        })
        .collect();
    let since = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(100));
    let slept = since.elapsed().as_micros().max(1) as u64;
    let mut out = format!("standstill: no new frame for {ms} ms; {} threads, busy ones first\n", opened.len());
    let mut lines: Vec<(u64, String)> = opened
        .iter()
        .filter_map(|(id, thread, before)| {
            let busy = used(thread.0).saturating_sub(*before) / 10 * 100 / slept;
            let (rip, stack) = stands(thread.0, &process_)?;
            Some((busy, format!("standstill: {busy:3} % {id} \"{}\" {}\n", name(thread.0), process_.chain(rip, &stack))))
        })
        .collect();
    lines.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, line) in lines {
        out.push_str(&line);
    }
    Some(out)
}
