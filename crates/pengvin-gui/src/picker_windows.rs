//! Windows' own window for choosing a folder or a file, opened by a process of its own. That window loads whatever other
//! programs added to Explorer into the process that opens it: one that hangs or crashes there took the launcher with it.

use std::ffi::{OsString, c_void};
use std::io::{Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use slint::winit_030::winit::raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};

/// The first argument of the process that opens the window.
pub const HELPER: &str = "--choose-window";
/// No window to be seen after this: another program is in its way.
const SHOWS_WITHIN: Duration = Duration::from_secs(20);
/// Nobody closes a window this fast: it never opened.
const TOO_FAST: Duration = Duration::from_millis(250);
/// Its window is closed, and its process still there after this: something of another program holds it.
const ENDS_WITHIN: Duration = Duration::from_secs(5);
const OPEN: &str = "open";
const FAILED: i32 = 3;
const CANCELLED: i32 = 4;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Folder,
    File,
    Files,
    Save,
}

#[repr(C)]
struct Message {
    window: *mut c_void,
    message: u32,
    wide: usize,
    long: isize,
    time: u32,
    at: [i32; 2],
}

type Each = unsafe extern "system" fn(*mut c_void, isize) -> i32;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetActiveWindow() -> *mut c_void;
    fn AllowSetForegroundWindow(process: u32) -> i32;
    fn SetForegroundWindow(window: *mut c_void) -> i32;
    fn EnableWindow(window: *mut c_void, on: i32) -> i32;
    fn IsWindowVisible(window: *mut c_void) -> i32;
    fn EnumWindows(each: Each, with: isize) -> i32;
    fn GetWindowThreadProcessId(window: *mut c_void, process: *mut u32) -> u32;
    fn MsgWaitForMultipleObjects(count: u32, handles: *const *mut c_void, all: i32, ms: u32, wake: u32) -> u32;
    fn PeekMessageW(message: *mut Message, window: *mut c_void, first: u32, last: u32, remove: u32) -> i32;
    fn TranslateMessage(message: *const Message) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn PostQuitMessage(code: i32);
    fn SetProcessDpiAwarenessContext(context: isize) -> i32;
    fn MessageBoxW(owner: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn OpenClipboard(window: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn GetClipboardData(format: u32) -> *mut c_void;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(window: *mut c_void, verb: *const u16, file: *const u16, with: *const u16, folder: *const u16, show: i32) -> isize;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalLock(memory: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(memory: *mut c_void) -> i32;
    fn GlobalSize(memory: *mut c_void) -> usize;
    fn GetCurrentProcess() -> *mut c_void;
    fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
}

/// Ends the helper without the goodbyes of what others loaded into it: one of them could hang there.
fn end(code: i32) -> ! {
    // SAFETY: this process's own handle.
    unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
    std::process::exit(code)
}

/// The window the chooser belongs to: it stays in front of it.
struct Owner(isize);

impl HasWindowHandle for Owner {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let window = std::num::NonZeroIsize::new(self.0).ok_or(HandleError::Unavailable)?;
        // SAFETY: only read by the chooser, and Windows checks a handle whose window is gone.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(window))) })
    }
}

impl HasDisplayHandle for Owner {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

/// The helper's side: opens the window and answers on its output, paths as UTF-16 with a 0 after each.
pub fn serve() -> ! {
    // SAFETY: PER_MONITOR_AWARE_V2; refused, and nothing changes, where it was said before.
    unsafe { SetProcessDpiAwarenessContext(-4) };
    let words: Vec<OsString> = std::env::args_os().skip(2).collect();
    let word = |at: usize| words.get(at).map(|word| word.to_string_lossy().into_owned()).unwrap_or_default();
    if word(0) == OPEN {
        const SHOW_NORMAL: i32 = 1;
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (verb, file) = (wide("open"), wide(&word(2)));
        // SAFETY: both strings end in 0 and live through the call; the other pointers may be null.
        let opened = unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SHOW_NORMAL)
        };
        end(if opened > 32 { 0 } else { FAILED });
    }
    let owner = Owner(word(1).parse().unwrap_or(0));
    let mut chooser = rfd::FileDialog::new().set_title(word(2)).set_parent(&owner);
    let started = Instant::now();
    let chosen = match word(0).as_str() {
        "folder" => chooser.pick_folder().into_iter().collect(),
        "file" => {
            // Without a folder Windows opens the one this program used last, whatever that was for.
            if !word(3).is_empty() {
                chooser = chooser.set_directory(word(3));
            }
            let kinds: Vec<String> = (5..words.len()).map(word).collect();
            if !kinds.is_empty() {
                chooser = chooser.add_filter(word(4), &kinds);
            }
            chooser.pick_file().into_iter().collect()
        }
        "save" => chooser.set_file_name(word(3)).save_file().into_iter().collect(),
        _ => {
            let kinds: Vec<String> = (4..words.len()).map(word).collect();
            if !kinds.is_empty() {
                chooser = chooser.add_filter(word(3), &kinds);
            }
            chooser.pick_files().unwrap_or_default()
        }
    };
    if chosen.is_empty() {
        end(if started.elapsed() < TOO_FAST { FAILED } else { CANCELLED });
    }
    let bytes: Vec<u8> = chosen
        .iter()
        .flat_map(|path: &PathBuf| path.as_os_str().encode_wide().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<_>>())
        .collect();
    let mut out = std::io::stdout();
    let told = out.write_all(&bytes).and_then(|()| out.flush());
    end(if told.is_ok() { 0 } else { FAILED })
}

fn paths(bytes: &[u8]) -> Vec<PathBuf> {
    let wide: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    wide.split(|&unit| unit == 0).filter(|path| !path.is_empty()).map(|path| PathBuf::from(OsString::from_wide(path))).collect()
}

/// Whether `process` shows a window.
fn shows(process: u32) -> bool {
    unsafe extern "system" fn each(window: *mut c_void, with: isize) -> i32 {
        // SAFETY: `with` is the pair below, alive while the windows are gone through on this thread.
        let asked = unsafe { &mut *(with as *mut (u32, bool)) };
        let mut process = 0;
        // SAFETY: plain queries.
        unsafe { GetWindowThreadProcessId(window, &mut process) };
        if process == asked.0 && unsafe { IsWindowVisible(window) } != 0 {
            asked.1 = true;
        }
        i32::from(!asked.1)
    }
    let mut asked = (process, false);
    // SAFETY: as in `each`.
    unsafe { EnumWindows(each, (&raw mut asked) as isize) };
    asked.1
}

/// Every kind of message (`QS_`) but a repaint. winit puts off a repaint that comes while it is inside one of its own
/// callbacks, as here, by asking for it again at once: taking those too never ends.
const NO_PAINT: u32 = 0x04FF & !0x0020;

/// This thread's messages while it waits: the launcher keeps answering Windows.
fn answer_messages() {
    const REMOVE: u32 = 1;
    /// So many at a time, whatever else asks for itself again.
    const ROUND: usize = 256;
    // SAFETY: the thread's own queue, as the chooser itself ran it when it was opened here.
    unsafe {
        let mut message: Message = std::mem::zeroed();
        for _ in 0..ROUND {
            const QUIT: u32 = 0x12;
            if PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, REMOVE | NO_PAINT << 16) == 0 {
                return;
            }
            if message.message == QUIT {
                PostQuitMessage(message.wide as i32);
                return;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// Opens a folder, a file or an address with whatever Windows has for it, from a process of its own too.
pub fn open(path: &str) {
    let helper = std::env::current_exe()
        .and_then(|program| Command::new(program).arg(HELPER).args([OPEN, "0", path]).stdin(Stdio::null()).stdout(Stdio::null()).spawn());
    match helper {
        // SAFETY: a plain call; what opens may come to the front.
        Ok(child) => unsafe { AllowSetForegroundWindow(child.id()); },
        Err(why) => eprintln!("{path} does not open: {why}"),
    }
}

/// What the player chose; nothing when they closed the window.
pub fn choose(kind: Kind, title: &str, more: &[&str]) -> Vec<PathBuf> {
    // SAFETY: the window in front of this thread's, or none.
    let owner = unsafe { GetActiveWindow() };
    match ask(kind, owner, title, more) {
        Ok(chosen) => chosen,
        Err(why) => {
            eprintln!("Windows' window for choosing did not work: {why}");
            by_clipboard(kind, owner, title)
        }
    }
}

fn ask(kind: Kind, owner: *mut c_void, title: &str, more: &[&str]) -> Result<Vec<PathBuf>, String> {
    let name = match kind {
        Kind::Folder => "folder",
        Kind::File => "file",
        Kind::Files => "files",
        Kind::Save => "save",
    };
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut child = Command::new(program)
        .arg(HELPER)
        .args([name, &(owner as isize).to_string(), title])
        .args(more)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    // SAFETY: a plain call; the chooser may come to the front.
    unsafe { AllowSetForegroundWindow(child.id()) };
    let mut out = child.stdout.take().ok_or("no output")?;
    let answer = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        out.read_to_end(&mut bytes).map(|_| bytes)
    });
    let (started, mut seen, mut last_shown) = (Instant::now(), false, Instant::now());
    let ended = loop {
        let handle = child.as_raw_handle();
        // SAFETY: the child's handle lives as long as `child`.
        unsafe { MsgWaitForMultipleObjects(1, &handle, 0, 200, NO_PAINT) };
        answer_messages();
        if let Some(ended) = child.try_wait().map_err(|error| error.to_string())? {
            break Ok(ended);
        }
        if shows(child.id()) {
            (seen, last_shown) = (true, Instant::now());
        }
        let why = match seen {
            false if started.elapsed() > SHOWS_WITHIN => "it did not open",
            true if last_shown.elapsed() > ENDS_WITHIN => "it closed and did not end",
            _ => continue,
        };
        let _ = child.kill();
        let _ = child.wait();
        break Err(why.to_owned());
    };
    if !owner.is_null() {
        // SAFETY: plain calls. A chooser that crashed leaves its owner switched off.
        unsafe {
            EnableWindow(owner, 1);
            SetForegroundWindow(owner);
        }
    }
    let ended = ended?;
    let bytes = answer.join().ok().and_then(Result::ok).unwrap_or_default();
    match ended.code() {
        Some(0) => Ok(paths(&bytes)),
        Some(CANCELLED) => Ok(Vec::new()),
        _ => Err(format!("it ended with {ended}")),
    }
}

/// The path in the clipboard, without the quotes that "Copy as path" puts around it.
fn copied() -> Option<PathBuf> {
    const UNICODE_TEXT: u32 = 13;
    // SAFETY: the memory is read within its size while it is locked and the clipboard is ours.
    let text = unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let memory = GetClipboardData(UNICODE_TEXT);
        let at = if memory.is_null() { std::ptr::null_mut() } else { GlobalLock(memory) };
        let text = (!at.is_null()).then(|| {
            let units = std::slice::from_raw_parts(at.cast::<u16>(), GlobalSize(memory) / 2);
            let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            GlobalUnlock(memory);
            text
        });
        CloseClipboard();
        text?
    };
    path_in(&text)
}

fn path_in(text: &str) -> Option<PathBuf> {
    let path = PathBuf::from(text.trim().trim_matches('"'));
    path.is_absolute().then_some(path)
}

fn by_clipboard(kind: Kind, owner: *mut c_void, title: &str) -> Vec<PathBuf> {
    if kind == Kind::Save {
        return Vec::new();
    }
    let what = if kind == Kind::Folder { "folder" } else { "file" };
    let text = format!(
        "Windows' window for choosing did not open. A program that changes Explorer may be in its way.\n\nAnother way: right-click the {what}, choose \"Copy as path\" (Windows 10: hold Shift), then press OK here."
    );
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(&text), wide(title));
    loop {
        const OK_CANCEL_WARNING: u32 = 0x31;
        // SAFETY: both texts end in 0.
        if unsafe { MessageBoxW(owner, text.as_ptr(), title.as_ptr(), OK_CANCEL_WARNING) } != 1 {
            return Vec::new();
        }
        if let Some(path) = copied().filter(|path| if kind == Kind::Folder { path.is_dir() } else { path.is_file() }) {
            return vec![path];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_comes_back_whole() {
        let given = [PathBuf::from(r"D:\Jogos\título ü"), PathBuf::from(r"C:\b")];
        let bytes: Vec<u8> = given.iter().flat_map(|p| p.as_os_str().encode_wide().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<_>>()).collect();
        assert_eq!(paths(&bytes), given);
        assert!(paths(&[]).is_empty());
    }

    #[test]
    fn a_copied_path_loses_its_quotes() {
        assert_eq!(path_in("\"C:\\a b\\c\" \r\n"), Some(PathBuf::from(r"C:\a b\c")));
        assert_eq!(path_in("hello"), None);
    }
}
