//! Windows: the launcher's few calls to the system (the Unix ones are in `mod.rs`).

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Opens a folder, a file or an address with whatever Windows has for it.
pub(super) fn open(path: &str) {
    pengvin_gui::picker::open(path);
}

/// Today's local date as year, month, day.
pub(super) fn local_date() -> (i32, u32, u32) {
    unsafe extern "C" {
        fn _time64(out: *mut i64) -> i64;
        fn _localtime64_s(tm_out: *mut libc::tm, t: *const i64) -> i32;
    }
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: a null argument only returns the time, and `tm` is writable.
    unsafe {
        let now = _time64(std::ptr::null_mut());
        _localtime64_s(&mut tm, &now);
    }
    (tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32)
}

/// Starts the new build's launcher and waits until it has its window.
/// How long experiments go on by themselves: Linux only, so there is never one.
#[derive(Clone, Copy)]
pub(super) enum TimeLimit {}

pub(super) fn open_next(mut next: Command, _exe: &Path, _automatic: Option<TimeLimit>) -> std::io::Result<()> {
    let mut child = next.arg("--report-opened").stdin(Stdio::null()).stdout(Stdio::piped()).spawn()?;
    let mut pipe = child.stdout.take().ok_or_else(|| std::io::Error::other("no pipe to the new launcher"))?;
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut byte = [0];
        let _ = tell.send(pipe.read_exact(&mut byte).map(|()| byte));
    });
    // A virus scanner reads the whole new program before it runs, on a slow disk for a minute.
    let ready = told.recv_timeout(std::time::Duration::from_secs(120));
    if matches!(ready, Ok(Ok([1]))) {
        return Ok(());
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(std::io::Error::other("The launcher didn’t confirm startup."))
}

pub(super) fn report_opened(_resume: Option<TimeLimit>) {
    let mut out = std::io::stdout();
    let _ = out.write_all(&[1]).and_then(|()| out.flush());
    // The launcher that waits for this byte ends now, and with it the pipe: whatever is printed later goes nowhere
    // instead of ending this one.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetStdHandle(which: u32, handle: *mut std::ffi::c_void) -> i32;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    if let Ok(nowhere) = std::fs::OpenOptions::new().write(true).open("NUL") {
        use std::os::windows::io::IntoRawHandle;
        // SAFETY: an open handle that is never closed.
        unsafe { SetStdHandle(STD_OUTPUT_HANDLE, nowhere.into_raw_handle().cast()) };
    }
}

/// The player's desktop, wherever Windows or OneDrive keeps it.
pub(super) fn desktop() -> std::path::PathBuf {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(folder: *const [u32; 4], flags: u32, token: usize, path: *mut *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(memory: *mut std::ffi::c_void);
    }
    /// `FOLDERID_Desktop`.
    const DESKTOP: [u32; 4] = [0xb4bf_cc3a, 0x424c_db2c, 0xe97f_29b0, 0x41c6_879a];
    let mut path = std::ptr::null_mut();
    // SAFETY: Windows gives a terminated path it allocated, freed here once.
    let found = unsafe {
        let found = (SHGetKnownFolderPath(&DESKTOP, 0, 0, &mut path) >= 0 && !path.is_null()).then(|| {
            let length = (0..).take_while(|&at| *path.add(at) != 0).count();
            std::path::PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(path, length)))
        });
        CoTaskMemFree(path.cast());
        found
    };
    found.filter(|desktop| desktop.is_dir()).unwrap_or_else(pengvin_core::paths::home)
}

/// Explorer with the file selected.
pub(super) fn show(file: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", file.display())).spawn();
}
