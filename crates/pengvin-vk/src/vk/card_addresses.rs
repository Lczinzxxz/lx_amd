//! The card's addresses on Windows: who maps what where, and a second mapping at an address of our choice.
//!
//! A process has one space of card addresses, filled through four calls of the graphics kernel (`D3DKMTReserve-`, `Map-`,
//! `UpdateGpuVirtualAddress`). The driver makes them for its own buffers. We stand in front of them, in our own process
//! only (the system's entry points in `win32u.dll`, in memory), and so learn which allocation lies at which address.

use std::ffi::{c_char, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

type Call = unsafe extern "system" fn(*mut c_void) -> i32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const c_char) -> *mut c_void;
    fn LoadLibraryA(name: *const c_char) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut u8;
    fn VirtualAlloc(at: *mut c_void, bytes: usize, kind: u32, protect: u32) -> *mut u8;
    fn VirtualProtect(at: *mut c_void, bytes: usize, protect: u32, old: *mut u32) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
    fn FlushInstructionCache(process: *mut c_void, at: *const c_void, bytes: usize) -> i32;
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Reserve {
    pub queue_or_adapter: u32,
    pub base: u64,
    pub lowest: u64,
    pub highest: u64,
    pub size: u64,
    pub kind: u32,
    pub driver_protection: u64,
    pub address: u64,
    pub fence: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Map {
    pub queue: u32,
    pub base: u64,
    pub lowest: u64,
    pub highest: u64,
    pub allocation: u32,
    pub offset_pages: u64,
    pub pages: u64,
    pub protection: u64,
    pub driver_protection: u64,
    pub reserved0: u32,
    pub reserved1: u64,
    pub address: u64,
    pub fence: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Operation {
    pub kind: u32,
    pub base: u64,
    pub size: u64,
    pub allocation_or_protection: u64,
    pub offset: u64,
    pub allocation_size: u64,
    pub protection: u64,
    pub driver_protection: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Update {
    pub device: u32,
    pub context: u32,
    pub fence: u32,
    pub count: u32,
    pub operations: *mut Operation,
    pub reserved0: u64,
    pub reserved1: u64,
    pub fence_value: u64,
    pub flags: u32,
}

const _: () = assert!(size_of::<Reserve>() == 72 && size_of::<Map>() == 104 && size_of::<Operation>() == 64 && size_of::<Update>() == 56);

static OWN: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static TELL: AtomicBool = AtomicBool::new(false);
static MAPS: Mutex<Vec<Map>> = Mutex::new(Vec::new());
static ADAPTER: AtomicUsize = AtomicUsize::new(0);

unsafe fn own(which: usize, args: *mut c_void) -> i32 {
    // SAFETY: set to the kept entry point before the call was put in place.
    let call: Call = unsafe { std::mem::transmute(OWN[which].load(Ordering::Acquire)) };
    unsafe { call(args) }
}

/// Where the driver looks for room by itself: from here up, so that the title's addresses below stay free.
const DRIVERS_OWN: u64 = 1 << 37;

unsafe extern "system" fn reserve(args: *mut c_void) -> i32 {
    // SAFETY: the driver's own arguments, for the length of the call.
    let asked = unsafe { &mut *args.cast::<Reserve>() };
    if asked.base == 0 && asked.lowest == 0x2_0000_0000 {
        asked.lowest = DRIVERS_OWN;
    }
    let result = unsafe { own(0, args) };
    let told = unsafe { *args.cast::<Reserve>() };
    ADAPTER.store(told.queue_or_adapter as usize, Ordering::Release);
    if TELL.load(Ordering::Relaxed) {
        eprintln!("card addresses: reserve {result:#x} {told:x?}");
    }
    result
}

unsafe extern "system" fn map(args: *mut c_void) -> i32 {
    // SAFETY: as in `reserve`.
    let asked = unsafe { &mut *args.cast::<Map>() };
    if asked.base == 0 && asked.lowest == 0x2_0000_0000 {
        asked.lowest = DRIVERS_OWN;
    }
    let result = unsafe { own(1, args) };
    let told = unsafe { *args.cast::<Map>() };
    if result >= 0 {
        MAPS.lock().unwrap_or_else(|e| e.into_inner()).push(told);
    }
    if TELL.load(Ordering::Relaxed) {
        eprintln!("card addresses: map {result:#x} {told:x?}");
    }
    result
}

unsafe extern "system" fn update(args: *mut c_void) -> i32 {
    let told = unsafe { *args.cast::<Update>() };
    if TELL.load(Ordering::Relaxed) {
        eprintln!("card addresses: update {told:x?}");
        for operation in unsafe { std::slice::from_raw_parts(told.operations, told.count.min(6) as usize) } {
            eprintln!("  {operation:x?}");
        }
    }
    let result = unsafe { own(2, args) };
    if TELL.load(Ordering::Relaxed) {
        eprintln!("  -> {result:#x}");
    }
    result
}

/// The start of an entry point of `win32u.dll`: `mov r10, rcx; mov eax, <number>; test [..], 1; jne; syscall; ret; int 2e; ret`.
fn is_entry(code: &[u8]) -> bool {
    code[..4] == [0x4c, 0x8b, 0xd1, 0xb8] && code[6..24] == [0, 0, 0xf6, 4, 0x25, 8, 3, 0xfe, 0x7f, 1, 0x75, 3, 0xf, 5, 0xc3, 0xcd, 0x2e, 0xc3]
}

/// Puts our three calls in front of the system's; before the driver is loaded.
pub fn watch(tell: bool) -> Result<(), String> {
    TELL.store(tell, Ordering::Relaxed);
    let names = [c"NtGdiDdDDIReserveGpuVirtualAddress", c"NtGdiDdDDIMapGpuVirtualAddress", c"NtGdiDdDDIUpdateGpuVirtualAddress"];
    let ours: [Call; 3] = [reserve, map, update];
    // SAFETY: names are NUL-terminated; code is read and written only where it is just what is expected.
    unsafe {
        let mut module = GetModuleHandleA(c"win32u.dll".as_ptr());
        if module.is_null() {
            module = LoadLibraryA(c"win32u.dll".as_ptr());
        }
        let kept = VirtualAlloc(std::ptr::null_mut(), 4096, 0x3000, 0x04);
        if module.is_null() || kept.is_null() {
            return Err("win32u.dll or memory is missing".into());
        }
        let entries = names.map(|name| GetProcAddress(module, name.as_ptr()));
        for (k, &entry) in entries.iter().enumerate() {
            if entry.is_null() || !is_entry(std::slice::from_raw_parts(entry, 32)) {
                return Err(format!("{:?} is not the entry point expected", names[k]));
            }
            std::ptr::copy_nonoverlapping(entry, kept.add(k * 32), 24);
        }
        let mut old = 0;
        VirtualProtect(kept.cast(), 4096, 0x20, &mut old);
        FlushInstructionCache(GetCurrentProcess(), kept.cast(), 4096);
        for (k, &entry) in entries.iter().enumerate() {
            OWN[k].store(kept.add(k * 32) as usize, Ordering::Release);
            if VirtualProtect(entry.cast(), 16, 0x40, &mut old) == 0 {
                return Err("the entry point cannot be written".into());
            }
            // jmp [rip+0], then the address.
            entry.cast::<[u8; 6]>().write_unaligned([0xff, 0x25, 0, 0, 0, 0]);
            entry.add(6).cast::<u64>().write_unaligned(ours[k] as usize as u64);
            VirtualProtect(entry.cast(), 16, old, &mut old);
            FlushInstructionCache(GetCurrentProcess(), entry.cast(), 16);
        }
    }
    Ok(())
}

/// Reserves `base..base + size` for us, reading as zero until something is mapped there.
pub fn take(base: u64, size: u64, kind: u32) -> Result<u64, i32> {
    let mut args = Reserve { queue_or_adapter: ADAPTER.load(Ordering::Acquire) as u32, base, lowest: base, highest: base + size, size, kind, ..Default::default() };
    let result = unsafe { own(0, (&raw mut args).cast()) };
    if result < 0 { Err(result) } else { Ok(args.address) }
}

/// What lies at the card address `from` also at `to`, both for `size` bytes (whole 64 KiB).
pub fn also_at(from: u64, to: u64, size: u64) -> Result<u64, String> {
    let maps = MAPS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let found = maps.iter().rev().find(|m| m.address <= from && from + size <= m.address + m.pages * 4096);
    let of = found.ok_or("no mapping seen there")?;
    let mut args = Map {
        base: to, lowest: 0, highest: 0, address: 0, fence: 0,
        offset_pages: of.offset_pages + (from - of.address) / 4096, pages: size / 4096, ..*of
    };
    let result = unsafe { own(1, (&raw mut args).cast()) };
    eprintln!("card addresses: second mapping {result:#x} {args:x?}");
    // 0x103 is STATUS_PENDING: done once the paging queue's fence is reached.
    if result < 0 { Err(format!("{result:#x}")) } else { Ok(args.address) }
}
