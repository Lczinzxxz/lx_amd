//! Windows: how the launcher is started. A double-click on `pengvin.exe` opens it, and it keeps no console window.

use std::ffi::OsString;
use std::os::windows::process::CommandExt;
use std::process::{Command, ExitCode, Stdio};

/// The arguments, with `gui` for a program started with none.
pub fn args() -> Vec<OsString> {
    let mut args: Vec<OsString> = std::env::args_os().collect();
    if cfg!(feature = "launcher") && args.len() == 1 {
        args.push("gui".into());
    }
    args
}

/// Started on its own for the launcher (Explorer, a shortcut), a console program gets a console window of its own, or
/// none at all where Windows follows the manifest (`consoleAllocationPolicy`, Windows 11 24H2 and later).
/// The launcher is started again with a console that has no window, which the game process and every tool it runs
/// then inherit: none of them opens one either. From a terminal nothing changes.
pub fn without_console() -> Option<ExitCode> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const STARTED: &str = "PENGVIN_NO_CONSOLE";
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    if !cfg!(feature = "launcher")
        || std::env::var_os(STARTED).is_some()
        || args().get(1).is_none_or(|command| command != "gui")
    {
        return None;
    }
    let mut ids = [0u32; 2];
    // SAFETY: the array holds the two entries it is said to.
    if unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 2) } > 1 {
        return None;
    }
    pengvin_win32::window::let_children_forward();
    let started = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .args(&args()[1..])
            .env(STARTED, "1")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    });
    // Without the second start the launcher still works, beside its console.
    started.ok().map(|_| ExitCode::SUCCESS)
}

/// The launcher has no console and no log of its own: what ends it is written to `logs/launcher.txt` and shown.
pub fn ended(why: &str) {
    let file = pengvin_core::paths::home().join("logs").join("launcher.txt");
    let _ = file.parent().map_or(Ok(()), std::fs::create_dir_all);
    let _ = std::fs::write(&file, format!("LX AMD {}\n{why}\n", crate::revision::COMMIT));
    // Not where a script or a test started it.
    if std::env::var_os("PENGVIN_NO_CONSOLE").is_some() {
        message(&format!("The launcher had to close:\n\n{why}\n\nThis is also in {}", file.display()));
    }
}

/// A panic of the launcher's own thread ends it: say so. Those of other threads end only their work.
pub fn tell_panics() {
    let before = std::panic::take_hook();
    let own = std::thread::current().id();
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        if std::thread::current().id() == own {
            ended(&info.to_string());
        }
    }));
}

/// The same for a fault below the launcher, in a graphics driver or in Windows itself: which module it was in.
pub fn tell_faults() {
    use pengvin_linux::winapi::EXCEPTION_POINTERS;
    type Filter = unsafe extern "system" fn(*mut EXCEPTION_POINTERS) -> i32;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetUnhandledExceptionFilter(filter: Option<Filter>) -> Option<Filter>;
    }
    static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    unsafe extern "system" fn filter(info: *mut EXCEPTION_POINTERS) -> i32 {
        // The launcher is lost at this point in any case; one fault is told, not one in the telling.
        if !TOLD.swap(true, std::sync::atomic::Ordering::AcqRel) {
            // SAFETY: Windows hands over a record that lives while the thread stands here.
            let (code, at) = unsafe { ((*(*info).ExceptionRecord).ExceptionCode, (*(*info).ExceptionRecord).ExceptionAddress as usize) };
            ended(&format!("A fault below the launcher: {:#x} in {}", code as u32, module_of(at)));
        }
        0
    }
    // SAFETY: the filter has the signature Windows calls and lives as long as the process.
    unsafe { SetUnhandledExceptionFilter(Some(filter)) };
}

/// The module an address lies in, by its file's name alone, and how far into it.
fn module_of(at: usize) -> String {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleExW(flags: u32, of: *const u16, module: *mut *mut std::ffi::c_void) -> i32;
    }
    const FROM_ADDRESS: u32 = 4;
    const UNCHANGED_REFCOUNT: u32 = 2;
    let mut module = std::ptr::null_mut();
    let mut name = [0u16; 1024];
    // SAFETY: an address and buffers of the sizes given.
    let len = unsafe {
        if GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, at as *const u16, &mut module) == 0 {
            return "no module".to_owned();
        }
        pengvin_linux::winapi::GetModuleFileNameW(module.cast(), name.as_mut_ptr(), name.len() as u32)
    };
    let path = String::from_utf16_lossy(&name[..(len as usize).min(name.len())]);
    format!("{}+{:#x}", path.rsplit('\\').next().unwrap_or("?"), at - module as usize)
}

fn message(text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(owner: *mut std::ffi::c_void, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    const ICON_ERROR: u32 = 0x10;
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide("LX AMD"));
    // SAFETY: both texts end in a zero and live until the window is closed.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), ICON_ERROR) };
}

/// Says why nothing opens: a double-click shows no console to read it in.
pub fn folder_refused(error: &std::io::Error) {
    let folder = pengvin_core::paths::home();
    eprintln!("Cannot use the program's folder {}: {error}", folder.display());
    if args().get(1).is_none_or(|command| command != "gui") {
        return;
    }
    let text = format!(
        "LX AMD keeps its settings and saves in its own folder, and Windows does not let it write there:\n\n{}\n\nMove the LX AMD folder to a place of your own, such as C:\\Games or the desktop, and start it again.\n\n({error})",
        folder.display()
    );
    message(&text);
}
