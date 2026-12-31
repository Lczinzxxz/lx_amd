//! Listeners on the machine's own loopback and HTTPS GETs for mods on Windows: the title's process
//! is on the machine's network, so both are made in it. A listener on 127.0.0.1 alone brings up no
//! firewall question.

use std::io;
use std::net::{Ipv4Addr, TcpListener};

use crate::host_fetch::{End, Get};

pub const HELPER: &str = "host-sockets-helper";

pub struct HostSockets;

impl HostSockets {
    pub fn start() -> io::Result<HostSockets> {
        Ok(HostSockets)
    }

    /// A TCP socket listening on 127.0.0.1:`port` (0 picks a free port), not blocking, and the
    /// port it is bound to.
    pub fn listen(&self, port: u16, _backlog: u32) -> io::Result<(TcpListener, u16)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        let bound = listener.local_addr()?.port();
        Ok((listener, bound))
    }

    /// The end of `get` on which [`crate::host_fetch::answer`] makes it and waits.
    pub fn get(&self, get: &Get) -> io::Result<End> {
        Ok(End::new(get.clone()))
    }
}

pub fn serve() -> ! {
    std::process::exit(0);
}
