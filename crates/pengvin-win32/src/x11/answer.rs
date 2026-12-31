use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use x11rb::{protocol::xproto::ConnectionExt, xcb_ffi::XCBConnection};

use crate::window::NativeWindow;

/// Whether the X server still answers. libxcb waits for a reply without a time limit, so a thread of its own does.
pub struct Question {
    connection: Arc<XCBConnection>,
    asked: Option<Receiver<()>>,
}

impl Question {
    pub fn alive(window: NativeWindow) -> Option<Self> {
        let NativeWindow::X11 { connection, .. } = window else { return None };
        // SAFETY: the display's live connection, which it never closes while the title runs, and which stays its own.
        let connection = unsafe { XCBConnection::from_raw_xcb_connection(connection, false) }.ok()?;
        Some(Self { connection: Arc::new(connection), asked: None })
    }

    pub fn answered(&mut self, wait: Duration) -> bool {
        if self.asked.is_none() {
            let (tell, asked) = channel();
            let connection = Arc::clone(&self.connection);
            let asking = std::thread::Builder::new().name("pengvin-x11-answer".into()).spawn(move || {
                let _ = connection.get_input_focus().map(|cookie| cookie.reply());
                let _ = tell.send(());
            });
            self.asked = asking.is_ok().then_some(asked);
        }
        let waits = self.asked.as_ref().is_some_and(|asked| asked.recv_timeout(wait) == Err(RecvTimeoutError::Timeout));
        if !waits {
            self.asked = None;
        }
        !waits
    }
}
