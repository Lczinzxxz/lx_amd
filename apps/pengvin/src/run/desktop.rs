//! The desktop as its compositor describes it.

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{Event, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1;

fn socket() -> Option<UnixStream> {
    let socket = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(std::env::var_os("WAYLAND_DISPLAY")?);
    UnixStream::connect(socket).ok()
}

/// The process of the Wayland compositor.
pub fn compositor() -> Option<i32> {
    let stream = socket()?;
    let mut peer = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    let read = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut peer).cast(), &mut size) };
    (read == 0 && peer.pid > 0).then_some(peer.pid)
}

/// The PCI vendor of the card the desktop draws on. `None` on X11, and where the compositor doesn't say or hangs.
pub fn card_vendor() -> Option<u32> {
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || tell.send(asked()));
    told.recv_timeout(Duration::from_secs(2)).ok()?
}

fn asked() -> Option<u32> {
    let connection = Connection::from_socket(socket()?).ok()?;
    let (globals, mut queue) = registry_queue_init::<MainDevice>(&connection).ok()?;
    let handle = queue.handle();
    // Version 4 is the first that names the card.
    let dmabuf: ZwpLinuxDmabufV1 = globals.bind(&handle, 4..=4, ()).ok()?;
    dmabuf.get_default_feedback(&handle, ());
    let mut main = MainDevice(None);
    queue.roundtrip(&mut main).ok()?;
    let node = main.0?;
    let path = format!("/sys/dev/char/{}:{}/device/vendor", libc::major(node), libc::minor(node));
    u32::from_str_radix(std::fs::read_to_string(path).ok()?.trim().strip_prefix("0x")?, 16).ok()
}

struct MainDevice(Option<libc::dev_t>);

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for MainDevice {
    fn event(
        main: &mut Self,
        _: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_linux_dmabuf_feedback_v1::Event::MainDevice { device } = event {
            main.0 = device.try_into().ok().map(libc::dev_t::from_ne_bytes);
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for MainDevice {
    fn event(_: &mut Self, _: &WlRegistry, _: Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(MainDevice: ignore ZwpLinuxDmabufV1);
