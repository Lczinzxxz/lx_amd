//! Discord's named pipe with a limit on every read and write, as the Unix socket has: a plain file
//! handle would wait for as long as Discord stays silent. The pipe is opened for overlapped I/O; a
//! transfer not done in time is cancelled.

use std::ffi::c_void;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const ERROR_IO_PENDING: i32 = 997;
const WAIT_OBJECT_0: u32 = 0;
const LIMIT_MS: u32 = 5_000;

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: *mut c_void,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(attributes: *const c_void, manual: i32, initial: i32, name: *const u16) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn ReadFile(file: *mut c_void, buffer: *mut u8, len: u32, done: *mut u32, overlapped: *mut Overlapped) -> i32;
    fn WriteFile(file: *mut c_void, buffer: *const u8, len: u32, done: *mut u32, overlapped: *mut Overlapped) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    fn CancelIoEx(file: *mut c_void, overlapped: *mut Overlapped) -> i32;
    fn GetOverlappedResult(file: *mut c_void, overlapped: *mut Overlapped, done: *mut u32, wait: i32) -> i32;
}

pub(super) struct Pipe(std::fs::File);

impl Pipe {
    pub(super) fn open(path: &Path) -> Result<Self> {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)
            .map(Self)
    }

    /// Starts one transfer with `start` and waits for it at most [`LIMIT_MS`].
    fn transfer(&mut self, start: impl FnOnce(*mut c_void, *mut Overlapped) -> i32) -> Result<usize> {
        let file: *mut c_void = self.0.as_raw_handle().cast();
        // SAFETY: an unnamed manual-reset event, closed below.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(Error::last_os_error());
        }
        let mut overlapped = Overlapped { internal: 0, internal_high: 0, offset: 0, offset_high: 0, event };
        let result = (|| {
            if start(file, &mut overlapped) == 0 {
                let why = Error::last_os_error();
                if why.raw_os_error() != Some(ERROR_IO_PENDING) {
                    return Err(why);
                }
            }
            // SAFETY: the event of the transfer just started.
            let in_time = unsafe { WaitForSingleObject(event, LIMIT_MS) } == WAIT_OBJECT_0;
            if !in_time {
                // SAFETY: cancels that transfer only; its end is waited for below.
                unsafe { CancelIoEx(file, &mut overlapped) };
            }
            let mut done = 0;
            // SAFETY: waits until the system is through with the buffer and the structure.
            let ok = unsafe { GetOverlappedResult(file, &mut overlapped, &mut done, 1) };
            if ok == 0 {
                return Err(if in_time { Error::last_os_error() } else { ErrorKind::TimedOut.into() });
            }
            Ok(done as usize)
        })();
        // SAFETY: created above, and no transfer uses it any more.
        unsafe { CloseHandle(event) };
        result
    }
}

impl Read for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let at = buffer.as_mut_ptr();
        // SAFETY: `buffer` outlives the transfer, which `transfer` sees to its end.
        self.transfer(|file, overlapped| unsafe { ReadFile(file, at, len, std::ptr::null_mut(), overlapped) })
    }
}

impl Write for Pipe {
    fn write(&mut self, buffer: &[u8]) -> Result<usize> {
        let len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let at = buffer.as_ptr();
        // SAFETY: as for `read`.
        self.transfer(|file, overlapped| unsafe { WriteFile(file, at, len, std::ptr::null_mut(), overlapped) })
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
