//! The 2026 Steam Controller's grips on Windows: PengVIn's own playback ([`grips`]) over Windows' HID instead of Linux's
//! hidraw. Steam or SDL has the controller open for its buttons at the same time; only sound for the grips is sent here.
//! How its collection is found and written beside them: sc-haptics (`device.rs`, GPL-3.0-or-later).

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::winapi::{CreateEventW, HANDLE};

#[path = "steam/grips.rs"]
pub mod grips;

const VENDOR: u16 = 0x28de;
/// Over the cable, over Bluetooth, and through either receiver.
const PRODUCTS: std::ops::RangeInclusive<u16> = 0x1302..=0x1305;
/// The collection of the maker's own reports, and the least it takes.
const OWN_PAGE: u16 = 0xff00;
const REPORT: usize = 64;
/// The longest a report may take to be sent.
const WRITE_MS: u32 = 100;

/// What of a report is looked at: that it is one.
pub struct Report;

impl Report {
    fn parse(data: &[u8]) -> Option<Self> {
        matches!((data.first()?, data.len()), (0x42, 54) | (0x45 | 0x47, 46)).then_some(Self)
    }
}

/// Windows gives each report the length of the collection's longest.
fn length(id: u8, given: usize) -> usize {
    given.min(match id {
        0x42 => 54,
        0x45 | 0x47 => 46,
        0x79 | 0x46 => 2,
        _ => given,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamClient {
    pub node: PathBuf,
    pub product: u16,
}

impl SteamClient {
    fn open_verified(&self) -> io::Result<File> {
        let (file, product) = File::open(&self.node)?;
        if product != self.product {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(file)
    }
}

/// The controllers' collections there are; whether one is a live controller only its reports tell.
pub(super) fn steam_grip_clients(_dev: &Path, _sys: &Path) -> Vec<SteamClient> {
    // What each path was: a mouse's or keyboard's collection is not asked again.
    static KNOWN: Mutex<Option<HashMap<PathBuf, Option<u16>>>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_default();
    let paths = paths();
    known.retain(|path, _| paths.contains(path));
    paths
        .into_iter()
        .filter_map(|node| {
            let product = *known.entry(node.clone()).or_insert_with(|| File::open(&node).ok().map(|(_, product)| product));
            Some(SteamClient { node, product: product? })
        })
        .collect()
}

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u64,
    event: HANDLE,
}

#[repr(C)]
struct Attributes {
    size: u32,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
#[derive(Default)]
struct Guid(u32, u16, u16, [u8; 8]);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const c_void, how: u32, flags: u32, template: HANDLE) -> HANDLE;
    fn ReadFile(file: HANDLE, into: *mut u8, bytes: u32, read: *mut u32, at: *mut Overlapped) -> i32;
    fn WriteFile(file: HANDLE, from: *const u8, bytes: u32, written: *mut u32, at: *mut Overlapped) -> i32;
    fn GetOverlappedResult(file: HANDLE, at: *const Overlapped, bytes: *mut u32, wait: i32) -> i32;
    fn GetOverlappedResultEx(file: HANDLE, at: *const Overlapped, bytes: *mut u32, ms: u32, alertable: i32) -> i32;
    fn CancelIoEx(file: HANDLE, at: *const Overlapped) -> i32;
    fn CloseHandle(handle: HANDLE) -> i32;
}

#[link(name = "hid")]
unsafe extern "system" {
    fn HidD_GetHidGuid(guid: *mut Guid);
    fn HidD_GetAttributes(file: HANDLE, attributes: *mut Attributes) -> u8;
    fn HidD_GetPreparsedData(file: HANDLE, data: *mut isize) -> u8;
    fn HidD_FreePreparsedData(data: isize) -> u8;
    fn HidP_GetCaps(data: isize, caps: *mut [u16; 32]) -> i32;
}

#[link(name = "cfgmgr32")]
unsafe extern "system" {
    fn CM_Get_Device_Interface_List_SizeW(len: *mut u32, class: *const Guid, device: *const u16, flags: u32) -> u32;
    fn CM_Get_Device_Interface_ListW(class: *const Guid, device: *const u16, list: *mut u16, len: u32, flags: u32) -> u32;
}

const PENDING: i32 = 997;
const INCOMPLETE: i32 = 996;
const TIMED_OUT: i32 = 258;

fn paths() -> Vec<PathBuf> {
    let mut guid = Guid::default();
    let mut len = 0;
    let mut list = Vec::new();
    // SAFETY: plain queries of the devices that are there, into memory of ours as long as told.
    unsafe {
        HidD_GetHidGuid(&mut guid);
        if CM_Get_Device_Interface_List_SizeW(&mut len, &guid, std::ptr::null(), 0) != 0 || len == 0 {
            return Vec::new();
        }
        list.resize(len as usize, 0u16);
        // One that came in between makes it too short: the next look has it.
        if CM_Get_Device_Interface_ListW(&guid, std::ptr::null(), list.as_mut_ptr(), len, 0) != 0 {
            return Vec::new();
        }
    }
    list.split(|&c| c == 0)
        .filter(|name| !name.is_empty())
        .map(String::from_utf16_lossy)
        .filter(|name| name.to_ascii_lowercase().contains("28de"))
        .map(PathBuf::from)
        .collect()
}

struct Incoming {
    at: Box<Overlapped>,
    bytes: Box<[u8]>,
    pending: bool,
}

struct Open {
    handle: HANDLE,
    incoming: Mutex<Incoming>,
    /// The event a write is waited for by; held while one is under way.
    written: Mutex<HANDLE>,
    longest: usize,
}

// SAFETY: Windows' handles are used from any thread; what a read or write needs lies under its lock.
unsafe impl Send for Open {}
unsafe impl Sync for Open {}

/// The collection, open for reads that do not wait and for writes, as Linux's device file is.
pub(crate) struct File(Arc<Open>);

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

fn overlapped(event: HANDLE) -> Overlapped {
    Overlapped { internal: 0, internal_high: 0, offset: 0, event }
}

impl File {
    /// The controller's own collection at `path`, and which product it is.
    fn open(path: &Path) -> io::Result<(Self, u16)> {
        const READ_WRITE: u32 = 0xc000_0000;
        const SHARED: u32 = 3;
        const EXISTING: u32 = 3;
        const OVERLAPPED: u32 = 0x4000_0000;
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let none = std::ptr::null_mut::<c_void>() as HANDLE;
        // SAFETY: a terminated path. The mouse's and the keyboard's collections refuse.
        let handle = unsafe { CreateFileW(name.as_ptr(), READ_WRITE, SHARED, std::ptr::null(), EXISTING, OVERLAPPED, none) };
        if handle as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: events without a name, set by hand.
        let [read, written] = [(); 2].map(|()| unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) });
        // Its drop closes all three from here on.
        let mut open = Open {
            handle,
            incoming: Mutex::new(Incoming { at: Box::new(overlapped(read)), bytes: Box::default(), pending: false }),
            written: Mutex::new(written),
            longest: 0,
        };
        let mut attributes = Attributes { size: size_of::<Attributes>() as u32, vendor: 0, product: 0, version: 0 };
        let mut caps = [0u16; 32];
        let mut data = 0;
        // SAFETY: an open device and room for its answers; what it lends is given back.
        let known = unsafe {
            HidD_GetAttributes(handle, &mut attributes) != 0 && HidD_GetPreparsedData(handle, &mut data) != 0 && {
                const SUCCESS: i32 = 0x0011_0000;
                let status = HidP_GetCaps(data, &mut caps);
                HidD_FreePreparsedData(data);
                status == SUCCESS
            }
        };
        let [_, page, longest_in, longest_out, ..] = caps;
        if !known
            || read as usize == 0
            || written as usize == 0
            || attributes.vendor != VENDOR
            || !PRODUCTS.contains(&attributes.product)
            || page != OWN_PAGE
            || longest_in == 0
            || usize::from(longest_out) < REPORT
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        open.longest = usize::from(longest_out);
        lock(&open.incoming).bytes = vec![0; usize::from(longest_in)].into();
        Ok((Self(Arc::new(open)), attributes.product))
    }

    pub(crate) fn try_clone(&self) -> io::Result<Self> {
        Ok(Self(Arc::clone(&self.0)))
    }
}

impl Read for File {
    /// The next report there is, else [`io::ErrorKind::WouldBlock`].
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let mut incoming = lock(&self.0.incoming);
        let Incoming { at, bytes, pending } = &mut *incoming;
        if !*pending {
            **at = overlapped(at.event);
            // SAFETY: both lie in boxes that outlive the read: the drop below waits for it.
            let started = unsafe { ReadFile(self.0.handle, bytes.as_mut_ptr(), bytes.len() as u32, std::ptr::null_mut(), &mut **at) };
            if started == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(PENDING) {
                    return Err(error);
                }
            }
            *pending = true;
        }
        let mut got = 0;
        // SAFETY: the read begun above or in an earlier call.
        if unsafe { GetOverlappedResult(self.0.handle, &**at, &mut got, 0) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(INCOMPLETE) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            *pending = false;
            return Err(error);
        }
        *pending = false;
        let report = &bytes[..got as usize];
        let n = report.first().map_or(0, |&id| length(id, report.len())).min(into.len());
        into[..n].copy_from_slice(&report[..n]);
        Ok(n)
    }
}

impl Write for &File {
    fn write(&mut self, report: &[u8]) -> io::Result<usize> {
        let event = lock(&self.0.written);
        let mut whole = vec![0; self.0.longest.max(report.len())];
        whole[..report.len()].copy_from_slice(report);
        let mut at = overlapped(*event);
        let mut sent = 0;
        // SAFETY: `whole` and `at` live until the write is over: each way out waits for that.
        unsafe {
            if WriteFile(self.0.handle, whole.as_ptr(), whole.len() as u32, std::ptr::null_mut(), &mut at) == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(PENDING) {
                    return Err(error);
                }
            }
            if GetOverlappedResultEx(self.0.handle, &at, &mut sent, WRITE_MS, 0) == 0 {
                let error = io::Error::last_os_error();
                if matches!(error.raw_os_error(), Some(INCOMPLETE | TIMED_OUT)) {
                    CancelIoEx(self.0.handle, &at);
                    GetOverlappedResult(self.0.handle, &at, &mut sent, 1);
                    return Err(io::ErrorKind::TimedOut.into());
                }
                return Err(error);
            }
        }
        Ok(report.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let incoming = self.incoming.get_mut().unwrap_or_else(|e| e.into_inner());
        let written = *self.written.get_mut().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a read under way ends before its memory goes; every handle is ours and closed once.
        unsafe {
            if incoming.pending {
                let mut got = 0;
                CancelIoEx(self.handle, &*incoming.at);
                GetOverlappedResult(self.handle, &*incoming.at, &mut got, 1);
            }
            for handle in [incoming.at.event, written, self.handle] {
                if handle as usize != 0 {
                    CloseHandle(handle);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_have_the_length_linux_gives_them() {
        let mut state = [0u8; 64];
        for (id, len) in [(0x42, 54), (0x45, 46), (0x47, 46)] {
            state[0] = id;
            assert!(Report::parse(&state[..length(id, 64)]).is_some());
            assert_eq!(length(id, 64), len);
        }
        assert_eq!(length(0x79, 64), 2);
        assert_eq!(length(0x44, 64), 64);
        assert!(Report::parse(&[]).is_none());
    }

    #[test]
    fn looking_for_controllers_needs_none() {
        for client in steam_grip_clients(Path::new(""), Path::new("")) {
            assert!(PRODUCTS.contains(&client.product));
        }
    }
}
