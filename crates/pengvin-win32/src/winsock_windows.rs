//! Native Windows `ws2_32.dll` backend with optional loopback-only egress enforcement.
//!
//! Forwards all Winsock symbols straight to the OS `ws2_32.dll` (`GetProcAddress`)
//! with zero translation overhead, only wrapping `connect`, `sendto`, `WSAConnect`,
//! and `WSASendTo` to enforce [`pengvin_linux::net::is_loopback_only`] when enabled.

#![allow(non_snake_case, non_camel_case_types, non_upper_case_globals)]

use std::ffi::{CString, c_char, c_int, c_void};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use pengvin_linux::winapi;

const AF_INET: u16 = 2;
const AF_INET6: u16 = 23;
const SOCKET_ERROR: c_int = -1;
const WSAEACCES: c_int = 10013;

#[repr(C)]
struct SOCKADDR_IN {
    sin_family: u16,
    sin_port: u16,
    sin_addr: [u8; 4],
    sin_zero: [u8; 8],
}

#[repr(C)]
struct SOCKADDR_IN6 {
    sin6_family: u16,
    sin6_port: u16,
    sin6_flowinfo: u32,
    sin6_addr: [u8; 16],
    sin6_scope_id: u32,
}

#[link(name = "ws2_32")]
unsafe extern "system" {
    fn WSASetLastError(iError: c_int);
}

static WS2_MOD: OnceLock<usize> = OnceLock::new();
static REAL_CONNECT: AtomicUsize = AtomicUsize::new(0);
static REAL_SENDTO: AtomicUsize = AtomicUsize::new(0);
static REAL_WSA_CONNECT: AtomicUsize = AtomicUsize::new(0);
static REAL_WSA_SENDTO: AtomicUsize = AtomicUsize::new(0);

fn ws2_module() -> Option<*mut c_void> {
    let raw = *WS2_MOD.get_or_init(|| {
        let name = winapi::to_wide("ws2_32.dll");
        // SAFETY: loads the standard Windows Sockets 2 DLL once for the process.
        unsafe { winapi::LoadLibraryW(name.as_ptr()) as usize }
    });
    (raw != 0).then_some(raw as *mut c_void)
}

fn proc_addr(sym: &str) -> Option<usize> {
    let lib = ws2_module()?;
    let cname = CString::new(sym).ok()?;
    // SAFETY: `lib` is `ws2_32.dll` and `cname` is NUL-terminated.
    let p = unsafe { winapi::GetProcAddress(lib, cname.as_ptr().cast::<u8>()) };
    (!p.is_null()).then_some(p as usize)
}

/// Returns `true` when `addr` is permitted under the current network policy.
unsafe fn allowed_sockaddr(addr: *const c_void, addr_len: c_int) -> bool {
    if !pengvin_linux::net::is_loopback_only().unwrap_or(false) || addr.is_null() || addr_len < 2 {
        return true;
    }
    // SAFETY: caller checked `addr != null` and `addr_len >= 2`.
    let family = unsafe { addr.cast::<u16>().read_unaligned() };
    match family {
        AF_INET if addr_len as usize >= size_of::<SOCKADDR_IN>() => {
            // SAFETY: length covers `SOCKADDR_IN`.
            let sin = unsafe { addr.cast::<SOCKADDR_IN>().read_unaligned() };
            let ip = Ipv4Addr::from(sin.sin_addr);
            ip.is_loopback() || ip.is_unspecified()
        }
        AF_INET6 if addr_len as usize >= size_of::<SOCKADDR_IN6>() => {
            // SAFETY: length covers `SOCKADDR_IN6`.
            let sin6 = unsafe { addr.cast::<SOCKADDR_IN6>().read_unaligned() };
            let ip = Ipv6Addr::from(sin6.sin6_addr);
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        _ => true,
    }
}

unsafe extern "win64" fn wrap_connect(
    s: usize,
    name: *const c_void,
    namelen: c_int,
) -> c_int {
    // SAFETY: checks destination against loopback-only policy before connecting.
    if unsafe { !allowed_sockaddr(name, namelen) } {
        unsafe { WSASetLastError(WSAEACCES) };
        return SOCKET_ERROR;
    }
    let raw = REAL_CONNECT.load(Ordering::Acquire);
    let f: unsafe extern "system" fn(usize, *const c_void, c_int) -> c_int =
        unsafe { std::mem::transmute(raw) };
    unsafe { f(s, name, namelen) }
}

unsafe extern "win64" fn wrap_sendto(
    s: usize,
    buf: *const c_char,
    len: c_int,
    flags: c_int,
    to: *const c_void,
    tolen: c_int,
) -> c_int {
    if !to.is_null() && unsafe { !allowed_sockaddr(to, tolen) } {
        unsafe { WSASetLastError(WSAEACCES) };
        return SOCKET_ERROR;
    }
    let raw = REAL_SENDTO.load(Ordering::Acquire);
    let f: unsafe extern "system" fn(usize, *const c_char, c_int, c_int, *const c_void, c_int) -> c_int =
        unsafe { std::mem::transmute(raw) };
    unsafe { f(s, buf, len, flags, to, tolen) }
}

unsafe extern "win64" fn wrap_wsa_connect(
    s: usize,
    name: *const c_void,
    namelen: c_int,
    caller_data: *mut c_void,
    callee_data: *mut c_void,
    sqos: *mut c_void,
    gqos: *mut c_void,
) -> c_int {
    if unsafe { !allowed_sockaddr(name, namelen) } {
        unsafe { WSASetLastError(WSAEACCES) };
        return SOCKET_ERROR;
    }
    let raw = REAL_WSA_CONNECT.load(Ordering::Acquire);
    let f: unsafe extern "system" fn(
        usize,
        *const c_void,
        c_int,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
    ) -> c_int = unsafe { std::mem::transmute(raw) };
    unsafe { f(s, name, namelen, caller_data, callee_data, sqos, gqos) }
}

unsafe extern "win64" fn wrap_wsa_sendto(
    s: usize,
    buffers: *mut c_void,
    buffer_count: u32,
    bytes_sent: *mut u32,
    flags: u32,
    to: *const c_void,
    tolen: c_int,
    overlapped: *mut c_void,
    completion: *mut c_void,
) -> c_int {
    if !to.is_null() && unsafe { !allowed_sockaddr(to, tolen) } {
        unsafe { WSASetLastError(WSAEACCES) };
        return SOCKET_ERROR;
    }
    let raw = REAL_WSA_SENDTO.load(Ordering::Acquire);
    let f: unsafe extern "system" fn(
        usize,
        *mut c_void,
        u32,
        *mut u32,
        u32,
        *const c_void,
        c_int,
        *mut c_void,
        *mut c_void,
    ) -> c_int = unsafe { std::mem::transmute(raw) };
    unsafe {
        f(
            s,
            buffers,
            buffer_count,
            bytes_sent,
            flags,
            to,
            tolen,
            overlapped,
            completion,
        )
    }
}

pub fn resolve(dll: &str, name: &str) -> Option<usize> {
    if !dll.eq_ignore_ascii_case("ws2_32.dll") && !dll.eq_ignore_ascii_case("wsock32.dll") {
        return None;
    }
    let name = match name.strip_prefix('#') {
        Some(ordinal) if dll.eq_ignore_ascii_case("ws2_32.dll") =>
            crate::winsock_ordinals::ordinal_name(ordinal)?,
        Some(_) => return None,
        None => name,
    };
    let real = proc_addr(name)?;
    match name {
        "connect" => {
            REAL_CONNECT.store(real, Ordering::Release);
            Some(wrap_connect as *const () as usize)
        }
        "sendto" => {
            REAL_SENDTO.store(real, Ordering::Release);
            Some(wrap_sendto as *const () as usize)
        }
        "WSAConnect" => {
            REAL_WSA_CONNECT.store(real, Ordering::Release);
            Some(wrap_wsa_connect as *const () as usize)
        }
        "WSASendTo" => {
            REAL_WSA_SENDTO.store(real, Ordering::Release);
            Some(wrap_wsa_sendto as *const () as usize)
        }
        _ => Some(real),
    }
}
