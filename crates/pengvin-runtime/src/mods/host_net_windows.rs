//! [`super::host_net`] on Windows: the listeners are made in this process
//! ([`pengvin_linux::host_sockets`]), and a mod gets the socket, which fits an `i32`.

use std::net::TcpListener;
use std::os::windows::io::{AsRawSocket, FromRawSocket, IntoRawSocket, RawSocket};
use std::sync::Mutex;

use pengvin_linux::host_sockets::HostSockets;

pub(super) fn start() {}

pub(super) fn helper() -> Option<&'static HostSockets> {
    Some(&HostSockets)
}

/// A mod's listeners, closed when it closes.
pub(super) struct Listeners {
    /// Its `mod.toml` says `network = true`.
    allowed: bool,
    /// Each socket given with the port it was bound to, so one the mod closed and whose number came
    /// back for something else is left alone.
    open: Mutex<Vec<(RawSocket, u16)>>,
}

impl Listeners {
    pub(super) fn new(allowed: bool) -> Self {
        Self { allowed, open: Mutex::default() }
    }

    fn listen(&self, port: u16, backlog: u32, out_port: *mut u16) -> i32 {
        if backlog > i32::MAX as u32 || !out_port.is_aligned() {
            return -libc::EINVAL;
        }
        if !self.allowed {
            return -libc::EACCES;
        }
        let (listener, bound) = match HostSockets.listen(port, backlog) {
            Ok(made) => made,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => return -libc::EADDRINUSE,
            // Windows keeps some ports for itself.
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return -libc::EACCES,
            Err(_) => return -libc::EIO,
        };
        let Ok(given) = i32::try_from(listener.as_raw_socket()) else {
            return -libc::EIO;
        };
        self.open.lock().unwrap_or_else(|e| e.into_inner()).push((listener.into_raw_socket(), bound));
        if !out_port.is_null() {
            // SAFETY: the mod lends an aligned `u16` for the call.
            unsafe { out_port.write(bound) };
        }
        given
    }

    /// Closes every listener the mod still holds.
    pub(super) fn close(&self) {
        for (socket, port) in std::mem::take(&mut *self.open.lock().unwrap_or_else(|e| e.into_inner())) {
            // SAFETY: only asked about until it is known to be the socket the mod was given.
            let listener = std::mem::ManuallyDrop::new(unsafe { TcpListener::from_raw_socket(socket) });
            if listener.local_addr().is_ok_and(|at| at.ip().is_loopback() && at.port() == port) {
                drop(std::mem::ManuallyDrop::into_inner(listener));
            }
        }
    }
}

pub(super) unsafe extern "C" fn listen_host_loopback_ffi(
    ctx: usize,
    port: u16,
    backlog: u32,
    out_port: *mut u16,
) -> i32 {
    // SAFETY: `ctx` is the mod's own context, as the host gave it.
    let Some(c) = (unsafe { super::mod_ctx(ctx) }) else {
        return -libc::EINVAL;
    };
    c.host_net.listen(port, backlog, out_port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mod_listens_until_it_closes() {
        let mut port = 0;
        assert_eq!(Listeners::new(false).listen(0, 4, &mut port), -libc::EACCES);
        let listeners = Listeners::new(true);
        assert!(listeners.listen(0, 4, &mut port) > 0 && port != 0);
        assert_eq!(listeners.listen(port, 4, std::ptr::null_mut()), -libc::EADDRINUSE);
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
        listeners.close();
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    }
}
