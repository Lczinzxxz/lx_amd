//! Minimal, self-contained Win32/NT FFI bindings for Windows x86-64.
//!
//! Windows 10+ functions that older MinGW import libraries omit (`VirtualAlloc2`,
//! `MapViewOfFile3`, `UnmapViewOfFile2`, `WaitOnAddress`, `WakeByAddress*`,
//! `SetThreadDescription`, `CreateWaitableTimerExW`, `GetCurrentThreadStackLimits`)
//! are resolved dynamically via `GetProcAddress` so the exact same code builds
//! cleanly on both `x86_64-pc-windows-gnu` and `x86_64-pc-windows-msvc`.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;
use std::sync::OnceLock;

pub type BOOL = i32;
pub type DWORD = u32;
pub type WORD = u16;
pub type BYTE = u8;
pub type LONG = i32;
pub type ULONG = u32;
pub type ULONGLONG = u64;
pub type SIZE_T = usize;
pub type ULONG_PTR = usize;
pub type DWORD64 = u64;
pub type HANDLE = *mut c_void;
pub type HMODULE = *mut c_void;
pub type HRESULT = i32;
pub type NTSTATUS = i32;
pub type LPVOID = *mut c_void;
pub type LPCVOID = *const c_void;
pub type LPCWSTR = *const u16;
pub type LPCSTR = *const u8;
pub type FARPROC = *mut c_void;

pub const FALSE: BOOL = 0;
pub const TRUE: BOOL = 1;
pub const INVALID_HANDLE_VALUE: HANDLE = (-1isize) as HANDLE;

// Memory protection flags
pub const PAGE_NOACCESS: DWORD = 0x01;
pub const PAGE_READONLY: DWORD = 0x02;
pub const PAGE_READWRITE: DWORD = 0x04;
pub const SEC_COMMIT: DWORD = 0x0800_0000;
pub const SEC_LARGE_PAGES: DWORD = 0x8000_0000;
pub const PAGE_WRITECOPY: DWORD = 0x08;
pub const PAGE_EXECUTE: DWORD = 0x10;
pub const PAGE_EXECUTE_READ: DWORD = 0x20;
pub const PAGE_EXECUTE_READWRITE: DWORD = 0x40;
pub const PAGE_EXECUTE_WRITECOPY: DWORD = 0x80;
pub const PAGE_GUARD: DWORD = 0x100;

// Memory allocation/free flags
pub const MEM_COMMIT: DWORD = 0x0000_1000;
pub const MEM_RESERVE: DWORD = 0x0000_2000;
pub const MEM_DECOMMIT: DWORD = 0x0000_4000;
pub const MEM_RELEASE: DWORD = 0x0000_8000;
pub const MEM_FREE: DWORD = 0x0001_0000;
pub const MEM_PRIVATE: DWORD = 0x0002_0000;
pub const MEM_MAPPED: DWORD = 0x0004_0000;
pub const MEM_RESET: DWORD = 0x0008_0000;
pub const MEM_RESERVE_PLACEHOLDER: DWORD = 0x0004_0000;
pub const MEM_REPLACE_PLACEHOLDER: DWORD = 0x0000_4000;
pub const MEM_PRESERVE_PLACEHOLDER: DWORD = 0x0000_0002;
pub const MEM_COALESCE_PLACEHOLDERS: DWORD = 0x0000_0001;
pub const MEM_WRITE_WATCH: DWORD = 0x0020_0000;
pub const MEM_IMAGE: DWORD = 0x0100_0000;
pub const WRITE_WATCH_FLAG_RESET: DWORD = 0x0000_0001;

// Extended parameter types for VirtualAlloc2 / MapViewOfFile3
pub const MEM_EXTENDED_PARAMETER_ADDRESS_REQUIREMENTS: u64 = 1;

// File mapping access
pub const FILE_MAP_WRITE: DWORD = 0x0002;
pub const FILE_MAP_READ: DWORD = 0x0004;
pub const FILE_MAP_ALL_ACCESS: DWORD = 0x000F_001F;
pub const FILE_MAP_EXECUTE: DWORD = 0x0020;

// Exception codes
pub const EXCEPTION_ACCESS_VIOLATION: DWORD = 0xC000_0005;
pub const EXCEPTION_GUARD_PAGE: DWORD = 0x8000_0001;
pub const EXCEPTION_DATATYPE_MISALIGNMENT: DWORD = 0x8000_0002;
pub const EXCEPTION_BREAKPOINT: DWORD = 0x8000_0003;
pub const EXCEPTION_SINGLE_STEP: DWORD = 0x8000_0004;
pub const EXCEPTION_ARRAY_BOUNDS_EXCEEDED: DWORD = 0xC000_008C;
pub const EXCEPTION_FLT_DENORMAL_OPERAND: DWORD = 0xC000_008D;
pub const EXCEPTION_FLT_DIVIDE_BY_ZERO: DWORD = 0xC000_008E;
pub const EXCEPTION_FLT_INEXACT_RESULT: DWORD = 0xC000_008F;
pub const EXCEPTION_FLT_INVALID_OPERATION: DWORD = 0xC000_0090;
pub const EXCEPTION_FLT_OVERFLOW: DWORD = 0xC000_0091;
pub const EXCEPTION_FLT_STACK_CHECK: DWORD = 0xC000_0092;
pub const EXCEPTION_FLT_UNDERFLOW: DWORD = 0xC000_0093;
pub const EXCEPTION_INT_DIVIDE_BY_ZERO: DWORD = 0xC000_0094;
pub const EXCEPTION_INT_OVERFLOW: DWORD = 0xC000_0095;
pub const EXCEPTION_PRIV_INSTRUCTION: DWORD = 0xC000_0096;
pub const EXCEPTION_ILLEGAL_INSTRUCTION: DWORD = 0xC000_001D;
pub const EXCEPTION_STACK_OVERFLOW: DWORD = 0xC000_00FD;

pub const EXCEPTION_CONTINUE_EXECUTION: LONG = -1;
pub const EXCEPTION_CONTINUE_SEARCH: LONG = 0;

// Thread access / priority
pub const THREAD_SUSPEND_RESUME: DWORD = 0x0002;
pub const THREAD_GET_CONTEXT: DWORD = 0x0008;
pub const THREAD_SET_CONTEXT: DWORD = 0x0010;
pub const THREAD_SET_INFORMATION: DWORD = 0x0020;
pub const THREAD_QUERY_INFORMATION: DWORD = 0x0040;
pub const THREAD_QUERY_LIMITED_INFORMATION: DWORD = 0x0800;
pub const THREAD_SET_LIMITED_INFORMATION: DWORD = 0x0400;

pub const THREAD_PRIORITY_IDLE: i32 = -15;
pub const THREAD_PRIORITY_LOWEST: i32 = -2;
pub const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
pub const THREAD_PRIORITY_NORMAL: i32 = 0;
pub const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
pub const THREAD_PRIORITY_HIGHEST: i32 = 2;
pub const THREAD_PRIORITY_TIME_CRITICAL: i32 = 15;
pub const THREAD_PRIORITY_ERROR_RETURN: i32 = i32::MAX;

// Waitable timer flags
pub const CREATE_WAITABLE_TIMER_MANUAL_RESET: DWORD = 0x0000_0001;
pub const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: DWORD = 0x0000_0002;
pub const TIMER_ALL_ACCESS: DWORD = 0x001F_0003;
pub const INFINITE: DWORD = 0xFFFF_FFFF;

// Wait errors
pub const ERROR_TIMEOUT: DWORD = 1460;
pub const WAIT_OBJECT_0: DWORD = 0;
pub const WAIT_TIMEOUT: DWORD = 258;

// Logical processor relations
#[allow(non_upper_case_globals)]
pub const RelationProcessorCore: u32 = 0;
#[allow(non_upper_case_globals)]
pub const RelationNumaNode: u32 = 1;
#[allow(non_upper_case_globals)]
pub const RelationCache: u32 = 2;
#[allow(non_upper_case_globals)]
pub const RelationProcessorPackage: u32 = 3;
#[allow(non_upper_case_globals)]
pub const RelationGroup: u32 = 4;
#[allow(non_upper_case_globals)]
pub const CacheInstruction: u32 = 1;

// Context flags (x64)
pub const CONTEXT_AMD64: DWORD = 0x0010_0000;
pub const CONTEXT_CONTROL: DWORD = CONTEXT_AMD64 | 0x01;
pub const CONTEXT_INTEGER: DWORD = CONTEXT_AMD64 | 0x02;
pub const CONTEXT_SEGMENTS: DWORD = CONTEXT_AMD64 | 0x04;
pub const CONTEXT_FLOATING_POINT: DWORD = CONTEXT_AMD64 | 0x08;
pub const CONTEXT_DEBUG_REGISTERS: DWORD = CONTEXT_AMD64 | 0x10;
pub const CONTEXT_FULL: DWORD = CONTEXT_CONTROL | CONTEXT_INTEGER | CONTEXT_FLOATING_POINT;
pub const CONTEXT_ALL: DWORD =
    CONTEXT_CONTROL | CONTEXT_INTEGER | CONTEXT_SEGMENTS | CONTEXT_FLOATING_POINT | CONTEXT_DEBUG_REGISTERS;

pub const ERROR_INSUFFICIENT_BUFFER: DWORD = 122;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SYSTEM_INFO {
    pub wProcessorArchitecture: WORD,
    pub wReserved: WORD,
    pub dwPageSize: DWORD,
    pub lpMinimumApplicationAddress: LPVOID,
    pub lpMaximumApplicationAddress: LPVOID,
    pub dwActiveProcessorMask: ULONG_PTR,
    pub dwNumberOfProcessors: DWORD,
    pub dwProcessorType: DWORD,
    pub dwAllocationGranularity: DWORD,
    pub wProcessorLevel: WORD,
    pub wProcessorRevision: WORD,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MEMORY_BASIC_INFORMATION {
    pub BaseAddress: LPVOID,
    pub AllocationBase: LPVOID,
    pub AllocationProtect: DWORD,
    pub PartitionId: WORD,
    pub RegionSize: SIZE_T,
    pub State: DWORD,
    pub Protect: DWORD,
    pub Type: DWORD,
}

impl Default for MEMORY_BASIC_INFORMATION {
    fn default() -> Self {
        // SAFETY: all-zero is valid for MEMORY_BASIC_INFORMATION.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MEM_ADDRESS_REQUIREMENTS {
    pub LowestStartingAddress: LPVOID,
    pub HighestEndingAddress: LPVOID,
    pub Alignment: SIZE_T,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MEM_EXTENDED_PARAMETER {
    pub Type: u64,
    pub Value: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct GROUP_AFFINITY {
    pub Mask: ULONG_PTR,
    pub Group: WORD,
    pub Reserved: [WORD; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct EXCEPTION_RECORD {
    pub ExceptionCode: DWORD,
    pub ExceptionFlags: DWORD,
    pub ExceptionRecord: *mut EXCEPTION_RECORD,
    pub ExceptionAddress: LPVOID,
    pub NumberParameters: DWORD,
    pub ExceptionInformation: [ULONG_PTR; 15],
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct M128A {
    pub Low: u64,
    pub High: i64,
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct CONTEXT {
    pub P1Home: DWORD64,
    pub P2Home: DWORD64,
    pub P3Home: DWORD64,
    pub P4Home: DWORD64,
    pub P5Home: DWORD64,
    pub P6Home: DWORD64,
    pub ContextFlags: DWORD,
    pub MxCsr: DWORD,
    pub SegCs: WORD,
    pub SegDs: WORD,
    pub SegEs: WORD,
    pub SegFs: WORD,
    pub SegGs: WORD,
    pub SegSs: WORD,
    pub EFlags: DWORD,
    pub Dr0: DWORD64,
    pub Dr1: DWORD64,
    pub Dr2: DWORD64,
    pub Dr3: DWORD64,
    pub Dr6: DWORD64,
    pub Dr7: DWORD64,
    pub Rax: DWORD64,
    pub Rcx: DWORD64,
    pub Rdx: DWORD64,
    pub Rbx: DWORD64,
    pub Rsp: DWORD64,
    pub Rbp: DWORD64,
    pub Rsi: DWORD64,
    pub Rdi: DWORD64,
    pub R8: DWORD64,
    pub R9: DWORD64,
    pub R10: DWORD64,
    pub R11: DWORD64,
    pub R12: DWORD64,
    pub R13: DWORD64,
    pub R14: DWORD64,
    pub R15: DWORD64,
    pub Rip: DWORD64,
    pub FltSave: [u8; 512],
    pub VectorRegister: [M128A; 26],
    pub VectorControl: DWORD64,
    pub DebugControl: DWORD64,
    pub LastBranchToRip: DWORD64,
    pub LastBranchFromRip: DWORD64,
    pub LastExceptionToRip: DWORD64,
    pub LastExceptionFromRip: DWORD64,
}

impl CONTEXT {
    /// Returns the 16-byte XMM register `index` (0..16) stored inside `FltSave` (FXSAVE64 layout at offset +160).
    #[inline]
    pub fn xmm_bytes(&self, index: usize) -> [u8; 16] {
        debug_assert!(index < 16);
        let off = 160 + index * 16;
        let mut out = [0u8; 16];
        out.copy_from_slice(&self.FltSave[off..off + 16]);
        out
    }

    #[inline]
    pub fn set_xmm_bytes(&mut self, index: usize, val: [u8; 16]) {
        debug_assert!(index < 16);
        let off = 160 + index * 16;
        self.FltSave[off..off + 16].copy_from_slice(&val);
    }

    #[inline]
    pub fn gpr(&self, reg: u8) -> u64 {
        match reg & 15 {
            0 => self.Rax,
            1 => self.Rcx,
            2 => self.Rdx,
            3 => self.Rbx,
            4 => self.Rsp,
            5 => self.Rbp,
            6 => self.Rsi,
            7 => self.Rdi,
            8 => self.R8,
            9 => self.R9,
            10 => self.R10,
            11 => self.R11,
            12 => self.R12,
            13 => self.R13,
            14 => self.R14,
            _ => self.R15,
        }
    }

    #[inline]
    pub fn set_gpr(&mut self, reg: u8, val: u64) {
        match reg & 15 {
            0 => self.Rax = val,
            1 => self.Rcx = val,
            2 => self.Rdx = val,
            3 => self.Rbx = val,
            4 => self.Rsp = val,
            5 => self.Rbp = val,
            6 => self.Rsi = val,
            7 => self.Rdi = val,
            8 => self.R8 = val,
            9 => self.R9 = val,
            10 => self.R10 = val,
            11 => self.R11 = val,
            12 => self.R12 = val,
            13 => self.R13 = val,
            14 => self.R14 = val,
            _ => self.R15 = val,
        }
    }
}

#[repr(C)]
pub struct EXCEPTION_POINTERS {
    pub ExceptionRecord: *mut EXCEPTION_RECORD,
    pub ContextRecord: *mut CONTEXT,
}

pub type PVECTORED_EXCEPTION_HANDLER =
    Option<unsafe extern "system" fn(ExceptionInfo: *mut EXCEPTION_POINTERS) -> LONG>;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX_HEADER {
    pub Relationship: u32,
    pub Size: DWORD,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PROCESSOR_RELATIONSHIP {
    pub Flags: BYTE,
    pub EfficiencyClass: BYTE,
    pub Reserved: [BYTE; 20],
    pub GroupCount: WORD,
    pub GroupMask: [GROUP_AFFINITY; 1],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CACHE_RELATIONSHIP {
    pub Level: BYTE,
    pub Associativity: BYTE,
    pub LineSize: WORD,
    pub CacheSize: DWORD,
    pub Type: u32,
    pub Reserved: [BYTE; 18],
    pub GroupCount: WORD,
    pub GroupMask: GROUP_AFFINITY,
}

#[repr(C)]
pub struct MEMORYSTATUSEX {
    pub dwLength: DWORD,
    pub dwMemoryLoad: DWORD,
    pub ullTotalPhys: u64,
    pub ullAvailPhys: u64,
    pub ullTotalPageFile: u64,
    pub ullAvailPageFile: u64,
    pub ullTotalVirtual: u64,
    pub ullAvailVirtual: u64,
    pub ullAvailExtendedVirtual: u64,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn GlobalMemoryStatusEx(state: *mut MEMORYSTATUSEX) -> BOOL;
    pub fn GetCurrentProcess() -> HANDLE;
    pub fn GetCurrentProcessId() -> DWORD;
    pub fn GetCurrentProcessorNumber() -> DWORD;
    pub fn GetCurrentThread() -> HANDLE;
    pub fn GetCurrentThreadId() -> DWORD;
    pub fn TlsAlloc() -> DWORD;
    pub fn TlsFree(index: DWORD) -> BOOL;
    pub fn TlsSetValue(index: DWORD, value: LPVOID) -> BOOL;
    pub fn GetModuleFileNameW(module: HMODULE, file: *mut u16, size: DWORD) -> DWORD;
    pub fn K32EnumProcessModules(process: HANDLE, modules: *mut HMODULE, bytes: DWORD, needed: *mut DWORD) -> BOOL;
    pub fn GetSystemInfo(lpSystemInfo: *mut SYSTEM_INFO);
    pub fn GetLastError() -> DWORD;
    pub fn SetLastError(dwErrCode: DWORD);
    pub fn GetModuleHandleA(lpModuleName: LPCSTR) -> HMODULE;
    pub fn GetModuleHandleW(lpModuleName: LPCWSTR) -> HMODULE;
    pub fn LoadLibraryW(lpLibFileName: LPCWSTR) -> HMODULE;
    pub fn FreeLibrary(hLibModule: HMODULE) -> BOOL;
    pub fn GetProcAddress(hModule: HMODULE, lpProcName: LPCSTR) -> FARPROC;
    pub fn CloseHandle(hObject: HANDLE) -> BOOL;
    pub fn OpenThread(dwDesiredAccess: DWORD, bInheritHandle: BOOL, dwThreadId: DWORD) -> HANDLE;
    pub fn GetThreadPriority(hThread: HANDLE) -> i32;
    pub fn QueryThreadCycleTime(hThread: HANDLE, cycles: *mut u64) -> BOOL;
    pub fn SetThreadAffinityMask(hThread: HANDLE, mask: usize) -> usize;
    pub fn SetThreadPriority(hThread: HANDLE, nPriority: i32) -> BOOL;
    pub fn GetThreadGroupAffinity(hThread: HANDLE, GroupAffinity: *mut GROUP_AFFINITY) -> BOOL;
    pub fn SetThreadGroupAffinity(
        hThread: HANDLE,
        GroupAffinity: *const GROUP_AFFINITY,
        PreviousGroupAffinity: *mut GROUP_AFFINITY,
    ) -> BOOL;
    pub fn GetCurrentThreadStackLimits(LowLimit: *mut ULONG_PTR, HighLimit: *mut ULONG_PTR);
    pub fn VirtualAlloc(
        lpAddress: LPVOID,
        dwSize: SIZE_T,
        flAllocationType: DWORD,
        flProtect: DWORD,
    ) -> LPVOID;
    pub fn VirtualFree(lpAddress: LPVOID, dwSize: SIZE_T, dwFreeType: DWORD) -> BOOL;
    pub fn VirtualProtect(
        lpAddress: LPVOID,
        dwSize: SIZE_T,
        flNewProtect: DWORD,
        lpflOldProtect: *mut DWORD,
    ) -> BOOL;
    pub fn VirtualQuery(
        lpAddress: LPCVOID,
        lpBuffer: *mut MEMORY_BASIC_INFORMATION,
        dwLength: SIZE_T,
    ) -> SIZE_T;
    pub fn FlushInstructionCache(
        hProcess: HANDLE,
        lpBaseAddress: LPCVOID,
        dwSize: SIZE_T,
    ) -> BOOL;
    pub fn CreateFileMappingW(
        hFile: HANDLE,
        lpFileMappingAttributes: LPVOID,
        flProtect: DWORD,
        dwMaximumSizeHigh: DWORD,
        dwMaximumSizeLow: DWORD,
        lpName: LPCWSTR,
    ) -> HANDLE;
    pub fn MapViewOfFile(
        hFileMappingObject: HANDLE,
        dwDesiredAccess: DWORD,
        dwFileOffsetHigh: DWORD,
        dwFileOffsetLow: DWORD,
        dwNumberOfBytesToMap: SIZE_T,
    ) -> LPVOID;
    pub fn UnmapViewOfFile(lpBaseAddress: LPCVOID) -> BOOL;
    pub fn ReadProcessMemory(
        hProcess: HANDLE,
        lpBaseAddress: LPCVOID,
        lpBuffer: LPVOID,
        nSize: SIZE_T,
        lpNumberOfBytesRead: *mut SIZE_T,
    ) -> BOOL;
    pub fn QueryPerformanceCounter(lpPerformanceCount: *mut i64) -> BOOL;
    pub fn QueryPerformanceFrequency(lpFrequency: *mut i64) -> BOOL;
    pub fn SetWaitableTimer(
        hTimer: HANDLE,
        lpDueTime: *const i64,
        lPeriod: LONG,
        pfnCompletionRoutine: LPVOID,
        lpArgToCompletionRoutine: LPVOID,
        fResume: BOOL,
    ) -> BOOL;
    pub fn WaitForSingleObject(hHandle: HANDLE, dwMilliseconds: DWORD) -> DWORD;
    pub fn Sleep(dwMilliseconds: DWORD);
    pub fn SwitchToThread() -> BOOL;
    pub fn AddVectoredExceptionHandler(
        First: ULONG,
        Handler: PVECTORED_EXCEPTION_HANDLER,
    ) -> LPVOID;
    pub fn RemoveVectoredExceptionHandler(Handle: LPVOID) -> ULONG;
    pub fn GetLogicalProcessorInformationEx(
        RelationshipType: u32,
        Buffer: LPVOID,
        ReturnedLength: *mut DWORD,
    ) -> BOOL;
    pub fn ExitProcess(uExitCode: u32) -> !;
    pub fn TerminateProcess(hProcess: HANDLE, uExitCode: u32) -> BOOL;
    pub fn WriteFile(
        hFile: HANDLE,
        lpBuffer: LPCVOID,
        nNumberOfBytesToWrite: DWORD,
        lpNumberOfBytesWritten: *mut DWORD,
        lpOverlapped: LPVOID,
    ) -> BOOL;
    pub fn GetStdHandle(nStdHandle: DWORD) -> HANDLE;
    pub fn SuspendThread(hThread: HANDLE) -> DWORD;
    pub fn ResumeThread(hThread: HANDLE) -> DWORD;
    pub fn GetThreadContext(hThread: HANDLE, lpContext: *mut CONTEXT) -> BOOL;
    pub fn SetThreadContext(hThread: HANDLE, lpContext: *const CONTEXT) -> BOOL;
    // CaptureStackBackTrace is a Windows SDK macro, not the import library symbol.
    #[link_name = "RtlCaptureStackBackTrace"]
    pub fn CaptureStackBackTrace(
        FramesToSkip: ULONG,
        FramesToCapture: ULONG,
        BackTrace: *mut LPVOID,
        BackTraceHash: *mut ULONG,
    ) -> WORD;
    pub fn SetThreadStackGuarantee(StackSizeInBytes: *mut ULONG) -> BOOL;
    pub fn CreateEventW(
        lpEventAttributes: LPVOID,
        bManualReset: BOOL,
        bInitialState: BOOL,
        lpName: LPCWSTR,
    ) -> HANDLE;
    pub fn SetEvent(hEvent: HANDLE) -> BOOL;
    pub fn ResetEvent(hEvent: HANDLE) -> BOOL;
    pub fn CreateSemaphoreW(
        lpSemaphoreAttributes: LPVOID,
        lInitialCount: LONG,
        lMaximumCount: LONG,
        lpName: LPCWSTR,
    ) -> HANDLE;
    pub fn ReleaseSemaphore(
        hSemaphore: HANDLE,
        lReleaseCount: LONG,
        lpPreviousCount: *mut LONG,
    ) -> BOOL;
    pub fn WaitForMultipleObjects(
        nCount: DWORD,
        lpHandles: *const HANDLE,
        bWaitAll: BOOL,
        dwMilliseconds: DWORD,
    ) -> DWORD;
    pub fn GetWriteWatch(
        dwFlags: DWORD,
        lpBaseAddress: LPVOID,
        dwRegionSize: SIZE_T,
        lpAddresses: *mut LPVOID,
        lpdwCount: *mut ULONG_PTR,
        lpdwGranularity: *mut DWORD,
    ) -> u32;
    pub fn ResetWriteWatch(lpBaseAddress: LPVOID, dwRegionSize: SIZE_T) -> u32;
}

#[link(name = "winmm")]
unsafe extern "system" {
    pub fn timeBeginPeriod(uPeriod: u32) -> u32;
    pub fn timeEndPeriod(uPeriod: u32) -> u32;
}

pub const STD_ERROR_HANDLE: DWORD = (-12i32) as DWORD;

pub fn write_stderr_raw(bytes: &[u8]) {
    // SAFETY: best-effort unbuffered write for crash/fault handlers.
    unsafe {
        let h = GetStdHandle(STD_ERROR_HANDLE);
        if !h.is_null() && h != INVALID_HANDLE_VALUE {
            let mut written = 0u32;
            WriteFile(
                h,
                bytes.as_ptr().cast(),
                bytes.len().min(u32::MAX as usize) as u32,
                &mut written,
                std::ptr::null_mut(),
            );
        }
    }
}

fn kernelbase_proc(name: &[u8]) -> FARPROC {
    debug_assert!(name.ends_with(b"\0"));
    static KB: OnceLock<usize> = OnceLock::new();
    let h = *KB.get_or_init(|| {
        // SAFETY: kernelbase.dll is loaded in every Windows process.
        unsafe {
            let h = GetModuleHandleA(b"kernelbase.dll\0".as_ptr());
            if !h.is_null() {
                h as usize
            } else {
                GetModuleHandleA(b"kernel32.dll\0".as_ptr()) as usize
            }
        }
    }) as HMODULE;
    if h.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: NUL-terminated ASCII symbol name.
    let p = unsafe { GetProcAddress(h, name.as_ptr()) };
    if !p.is_null() {
        return p;
    }
    // Fallback to kernel32.dll
    // SAFETY: NUL-terminated ASCII names.
    unsafe {
        let k32 = GetModuleHandleA(b"kernel32.dll\0".as_ptr());
        if k32.is_null() {
            std::ptr::null_mut()
        } else {
            GetProcAddress(k32, name.as_ptr())
        }
    }
}

// Dynamic loaders for Windows 8/10+ synchronization & memory APIs.
pub type PFN_WaitOnAddress =
    unsafe extern "system" fn(LPCVOID, LPVOID, SIZE_T, DWORD) -> BOOL;
pub type PFN_WakeByAddressSingle = unsafe extern "system" fn(LPVOID);
pub type PFN_WakeByAddressAll = unsafe extern "system" fn(LPVOID);
pub type PFN_SetThreadDescription = unsafe extern "system" fn(HANDLE, LPCWSTR) -> HRESULT;
pub type PFN_CreateWaitableTimerExW =
    unsafe extern "system" fn(LPVOID, LPCWSTR, DWORD, DWORD) -> HANDLE;
pub type PFN_VirtualAlloc2 = unsafe extern "system" fn(
    HANDLE,
    LPVOID,
    SIZE_T,
    DWORD,
    DWORD,
    *mut MEM_EXTENDED_PARAMETER,
    ULONG,
) -> LPVOID;
pub type PFN_MapViewOfFile3 = unsafe extern "system" fn(
    HANDLE,
    HANDLE,
    LPVOID,
    u64,
    SIZE_T,
    ULONG,
    ULONG,
    *mut MEM_EXTENDED_PARAMETER,
    ULONG,
) -> LPVOID;
pub type PFN_UnmapViewOfFile2 = unsafe extern "system" fn(HANDLE, LPVOID, ULONG) -> BOOL;

fn load_opt<T: Copy>(name: &'static [u8]) -> Option<T> {
    let p = kernelbase_proc(name);
    if p.is_null() {
        None
    } else {
        // SAFETY: caller matches the exact Win32 ABI signature.
        Some(unsafe { std::mem::transmute_copy(&p) })
    }
}

pub fn wait_on_address() -> Option<PFN_WaitOnAddress> {
    static FN: OnceLock<Option<PFN_WaitOnAddress>> = OnceLock::new();
    *FN.get_or_init(|| load_opt(b"WaitOnAddress\0"))
}

pub fn wake_by_address_single() -> Option<PFN_WakeByAddressSingle> {
    static FN: OnceLock<Option<PFN_WakeByAddressSingle>> = OnceLock::new();
    *FN.get_or_init(|| load_opt(b"WakeByAddressSingle\0"))
}

pub fn wake_by_address_all() -> Option<PFN_WakeByAddressAll> {
    static FN: OnceLock<Option<PFN_WakeByAddressAll>> = OnceLock::new();
    *FN.get_or_init(|| load_opt(b"WakeByAddressAll\0"))
}

pub fn set_thread_description() -> Option<PFN_SetThreadDescription> {
    static FN: OnceLock<Option<PFN_SetThreadDescription>> = OnceLock::new();
    *FN.get_or_init(|| load_opt(b"SetThreadDescription\0"))
}

pub fn create_waitable_timer_ex_w() -> Option<PFN_CreateWaitableTimerExW> {
    static FN: OnceLock<Option<PFN_CreateWaitableTimerExW>> = OnceLock::new();
    *FN.get_or_init(|| load_opt(b"CreateWaitableTimerExW\0"))
}

pub fn virtual_alloc2() -> Option<PFN_VirtualAlloc2> {
    static FN: OnceLock<Option<PFN_VirtualAlloc2>> = OnceLock::new();
    *FN.get_or_init(|| load_opt(b"VirtualAlloc2\0"))
}

/// What Windows says of a whole allocation (`WIN32_MEMORY_REGION_INFORMATION`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryRegion {
    pub base: usize,
    pub protect: u32,
    pub flags: u32,
    pub bytes: usize,
    pub committed: usize,
}

/// The allocation `at` is in, `None` for a free address. Unlike `VirtualQuery` it does not go through the pages.
pub fn allocation_of(at: usize) -> Option<MemoryRegion> {
    type Ask = unsafe extern "system" fn(HANDLE, *const c_void, u32, *mut c_void, usize, *mut usize) -> BOOL;
    static FN: OnceLock<Option<Ask>> = OnceLock::new();
    let ask = (*FN.get_or_init(|| load_opt(b"QueryVirtualMemoryInformation\0")))?;
    let mut region = MemoryRegion::default();
    // SAFETY: MemoryRegionInfo (0) of this process, into a structure of its size.
    let got = unsafe { ask(GetCurrentProcess(), at as _, 0, (&raw mut region).cast(), size_of::<MemoryRegion>(), std::ptr::null_mut()) };
    (got != 0 && region.bytes != 0).then_some(region)
}

pub fn map_view_of_file3() -> Option<PFN_MapViewOfFile3> {
    static FN: OnceLock<Option<PFN_MapViewOfFile3>> = OnceLock::new();
    *FN.get_or_init(|| load_opt(b"MapViewOfFile3\0"))
}

pub fn unmap_view_of_file2() -> Option<PFN_UnmapViewOfFile2> {
    static FN: OnceLock<Option<PFN_UnmapViewOfFile2>> = OnceLock::new();
    *FN.get_or_init(|| load_opt(b"UnmapViewOfFile2\0"))
}

/// Converts a UTF-8 string to a NUL-terminated UTF-16 `Vec<u16>`.
pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[link(name = "advapi32")]
unsafe extern "system" {
    pub fn RegGetValueW(
        hkey: usize,
        lpSubKey: LPCWSTR,
        lpValue: LPCWSTR,
        dwFlags: DWORD,
        pdwType: *mut DWORD,
        pvData: LPVOID,
        pcbData: *mut DWORD,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn GetDiskFreeSpaceExW(lpDirectoryName: LPCWSTR, lpFreeBytesAvailable: *mut u64, lpTotalNumberOfBytes: *mut u64, lpTotalNumberOfFreeBytes: *mut u64) -> BOOL;
}
