//! The title's life cycle. A console title is never told it is closing:
//! quitting it or launching a new game first suspends it (its suspend
//! routines run, and it has a second to save) and then ends the process.
//! Closing the title's window does the same here; a new launch then starts
//! `larp` again, which waits for this process to be gone.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread::ThreadId;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_sys::Win32::UI::WindowsAndMessaging::{self as wm, HMENU};
use windows_sys::core::{PCSTR, PCWSTR, w};

use crate::{HleModule, hle_export};

type Routine = extern "system" fn(quiesced: u8, context: *mut c_void);

// Port of VIctory's constrained-before-quiesced delivery. A desktop host
// does not deliver the constrained notification on a title window close.
type Registration = (usize, Routine, usize);
struct Subscribers {
    entries: Vec<Registration>,
    running: Vec<(usize, ThreadId)>,
}
struct Notifications {
    subscribers: Mutex<Subscribers>,
    done: Condvar,
}
impl Notifications {
    const fn new() -> Self {
        Self { subscribers: Mutex::new(Subscribers { entries: Vec::new(), running: Vec::new() }), done: Condvar::new() }
    }

    fn register(&self, routine: Option<Routine>, context: *mut c_void, out: *mut usize) -> u32 {
        let Some(routine) = routine else { return ERROR_INVALID_PARAMETER };
        if out.is_null() { return ERROR_INVALID_PARAMETER; }
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut state = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the title provides room for its token; publish it before the callback can run.
        unsafe { out.write(id) };
        state.entries.push((id, routine, context as usize));
        0
    }

    fn unregister(&self, id: usize) {
        let me = std::thread::current().id();
        let mut state = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        state.entries.retain(|entry| entry.0 != id);
        while state.running.iter().any(|t| t.0 == id && t.1 != me) {
            state = self.done.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn notify(&self) {
        let ids: Vec<_> = self.subscribers.lock().unwrap_or_else(|e| e.into_inner()).entries.iter().map(|e| e.0).collect();
        let me = std::thread::current().id();
        for id in ids {
            let mut state = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            let Some((_, routine, context)) = state.entries.iter().find(|e| e.0 == id).copied() else { continue };
            state.running.push((id, me));
            drop(state);
            routine(1, context as *mut c_void);
            let mut state = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(i) = state.running.iter().rposition(|v| *v == (id, me)) { state.running.swap_remove(i); }
            drop(state);
            self.done.notify_all();
        }
    }
}

static CONSTRAINED: Notifications = Notifications::new();
static ROUTINES: Notifications = Notifications::new();

fn constrain_then_suspend(constrained: &Notifications, suspend: &Notifications) {
    constrained.notify();
    suspend.notify();
}

#[cfg(test)]
mod suspend_tests {
    use super::*;

    #[test]
    fn constrain_precedes_quiesce_and_can_cancel_a_later_callback() {
        struct State { suspend: Notifications, cancel: usize, calls: Mutex<Vec<u8>> }
        extern "system" fn prepare(flag: u8, ctx: *mut c_void) {
            // SAFETY: these callbacks run on this test's thread while the state lives.
            let s = unsafe { &*ctx.cast::<State>() };
            s.calls.lock().unwrap().push(flag);
            s.suspend.unregister(s.cancel);
        }
        extern "system" fn save(flag: u8, ctx: *mut c_void) {
            // SAFETY: same caller-owned test context as `prepare`.
            unsafe { &*ctx.cast::<State>() }.calls.lock().unwrap().push(1 + flag);
        }
        let mut s = State { suspend: Notifications::new(), cancel: 0, calls: Default::default() };
        let ctx = std::ptr::from_mut(&mut s).cast();
        let constrained = Notifications::new();
        let mut id = 0;
        assert_eq!(constrained.register(Some(prepare), ctx, &mut id), 0);
        assert_eq!(s.suspend.register(Some(save), ctx, &mut s.cancel), 0);
        assert_eq!(s.suspend.register(Some(save), ctx, &mut id), 0);
        constrain_then_suspend(&constrained, &s.suspend);
        assert_eq!(*s.calls.lock().unwrap(), [1, 2]);
    }
}

/// How long the console lets suspend routines run before it ends the title.
const SUSPEND_DEADLINE: Duration = Duration::from_secs(1);

const ERROR_INVALID_PARAMETER: u32 = 87;

pub extern "system" fn RegisterAppStateChangeNotification(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    ROUTINES.register(routine, context, registration)
}

pub extern "system" fn UnregisterAppStateChangeNotification(registration: usize) {
    ROUTINES.unregister(registration);
}

pub extern "system" fn RegisterAppConstrainedChangeNotification(
    routine: Option<Routine>, context: *mut c_void, registration: *mut usize,
) -> u32 {
    CONSTRAINED.register(routine, context, registration)
}

pub extern "system" fn UnregisterAppConstrainedChangeNotification(registration: usize) {
    CONSTRAINED.unregister(registration);
}

/// The window procedure a title window had before ours.
const TITLE_PROC: PCWSTR = w!("larp.wndproc");

pub extern "system" fn CreateWindowExW(
    ex_style: u32,
    class: PCWSTR,
    name: PCWSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExW(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// See [`CreateWindowExW`].
pub extern "system" fn CreateWindowExA(
    ex_style: u32,
    class: PCSTR,
    name: PCSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExA(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// A console title sizes its window to its render target (
/// the title: 3840x2160 on a Series X), which can exceed the host's screen.
/// A top-level window larger than the work area is shrunk to fit, keeping
/// its proportions, and centred; what it shows is scaled to it (the swap
/// chain stretches).
fn fit(parent: HWND, x: i32, y: i32, width: i32, height: i32) -> (i32, i32, i32, i32) {
    if !parent.is_null() || width <= 0 || height <= 0 {
        return (x, y, width, height);
    }
    let chosen = larp_gpu::selected_monitor_work_area();
    let mut area = RECT::default();
    let known = if let Some([left, top, right, bottom]) = chosen {
        area = RECT { left, top, right, bottom };
        true
    } else {
        // SAFETY: `area` receives the primary monitor's work area.
        unsafe { wm::SystemParametersInfoW(wm::SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) != 0 }
    };
    let fitted = fit_into(&area, width, height);
    if !known || (fitted == (width, height) && chosen.is_none()) {
        return (x, y, width, height);
    }
    tracing::debug!(width, height, to = ?fitted, "title window: fitted to the screen");
    let (w, h) = fitted;
    let left = area.left + (area.right - area.left - w) / 2;
    let top = area.top + (area.bottom - area.top - h) / 2;
    (left, top, w, h)
}

/// `width` x `height` scaled down to fit `area`, or unchanged if it fits
/// (or is `CW_USEDEFAULT`).
fn fit_into(area: &RECT, width: i32, height: i32) -> (i32, i32) {
    let (aw, ah) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 || aw <= 0 || ah <= 0 || (width <= aw && height <= ah) {
        return (width, height);
    }
    let scale = f64::min(
        f64::from(aw) / f64::from(width),
        f64::from(ah) / f64::from(height),
    );
    (
        (f64::from(width) * scale) as i32,
        (f64::from(height) * scale) as i32,
    )
}

/// Puts our procedure in front of the title's.
fn hook(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: a window this thread just created. The title's procedure is
    // stored before ours can run.
    unsafe {
        let title = wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC);
        wm::SetPropW(hwnd, TITLE_PROC, title as *mut c_void);
        wm::SetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC, window_proc as *const () as isize);
    }
    // The game's own icon on its window and the taskbar (`super::icon`), not larp.exe's.
    // SAFETY: a plain query on a window of this thread.
    if unsafe { wm::GetParent(hwnd) }.is_null() {
        super::icon::start(hwnd);
    }
    super::theme::apply(hwnd);
    detach_ime(hwnd);
}

/// Detaches the Windows IME from `hwnd` so CJK input methods (MS Pinyin,
/// Sogou, etc.) never pop up candidate boxes or intercept WASD/Shift keys
/// during gameplay. Opt out with `LARP_IME_DETACH=0`.
fn detach_ime(hwnd: HWND) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let enabled = *ENABLED.get_or_init(|| {
        std::env::var("LARP_IME_DETACH").ok().as_deref().map(str::trim) != Some("0")
    });
    if !enabled || hwnd.is_null() {
        return;
    }
    #[link(name = "imm32")]
    unsafe extern "system" {
        fn ImmAssociateContextEx(hwnd: HWND, himc: *mut c_void, flags: u32) -> i32;
    }
    // SAFETY: `hwnd` is a valid window handle on this thread; passing a null
    // HIMC with flags=0 detaches the IME only from this window.
    unsafe {
        let _ = ImmAssociateContextEx(hwnd, std::ptr::null_mut(), 0);
    }
}

fn mouse_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if matches!(message, wm::WM_KILLFOCUS | wm::WM_CANCELMODE) {
        super::gameinput::clear_menu_f10();
    }
    let f10 = wparam == 0x79
        && matches!(message, wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN | wm::WM_KEYUP | wm::WM_SYSKEYUP);
    if f10 && matches!(message, wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN) {
        super::gameinput::record_menu_f10(lparam & (1 << 30) != 0);
    }
    if super::gameinput::mouse::handle_window_message(hwnd, message, wparam, lparam) || f10 {
        // WM_SETCURSOR must return TRUE after supplying the hidden cursor.
        return Some(if message == wm::WM_SETCURSOR { 1 } else { 0 });
    }
    None
}

fn close_request(message: u32, wparam: WPARAM, owns_window: bool) -> Option<&'static str> {
    match message {
        wm::WM_SYSCOMMAND if wparam & 0xFFF0 == wm::SC_CLOSE as usize => Some("window closed"),
        wm::WM_CLOSE if owns_window => Some("window closed (WM_CLOSE)"),
        _ => None,
    }
}

pub(super) fn presentation_window_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if let Some(reason) = close_request(message, wparam, true) {
        mouse_message(hwnd, wm::WM_CANCELMODE, 0, 0);
        end_title(reason, Box::new(|| {}));
        return Some(0);
    }
    mouse_message(hwnd, message, wparam, lparam)
}

extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // A user close (close button, Alt+F4, window or taskbar menu); a
    // console title never sees one, nor a WM_CLOSE from it.
    // A WM_CLOSE sent straight (Task Manager's End task, Windows 11's Alt+Tab close, other
    // programs) is a close too: left to Windows it destroyed the window and the title ran on
    // without one, the process left running with nothing shown (Clancy 1.7.2).
    if let Some(reason) = close_request(message, wparam, larp_gpu::is_title_window(hwnd.cast())) {
        mouse_message(hwnd, wm::WM_CANCELMODE, 0, 0);
        end_title(reason, Box::new(|| {}));
        return 0;
    }
    // Alt or F10 puts a window into menu mode: the system runs a modal menu
    // loop on the thread that owns the window, which is the title's. The
    // title then stops (no frames, no input) until a key ends the loop, and
    // nothing shows it, since the window has no menu bar;
    // the title aborts itself about half a minute later. A console has no window
    // menu. The mouse still opens it from the title bar.
    if message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_KEYMENU as usize {
        return 0;
    }
    // Alt+Enter is the layer's (a console title has no such key): the
    // window the picture is shown in becomes a borderless one over its
    // monitor, or goes back.
    if message == wm::WM_SETTINGCHANGE {
        super::theme::apply_for_setting(hwnd, lparam);
    }
    if message == wm::WM_SETFOCUS {
        detach_ime(hwnd);
    }
    if larp_gpu::alt_enter(hwnd, message, wparam, lparam) {
        return 0;
    }
    if let Some(result) = mouse_message(hwnd, message, wparam, lparam) {
        return result;
    }
    // SAFETY: the procedure `hook` stored, called the way the system would.
    unsafe {
        let title = wm::GetPropW(hwnd, TITLE_PROC);
        if message == wm::WM_NCDESTROY {
            wm::RemovePropW(hwnd, TITLE_PROC);
        }
        let title = std::mem::transmute::<*mut c_void, wm::WNDPROC>(title);
        wm::CallWindowProcW(title, hwnd, message, wparam, lparam)
    }
}

#[cfg(test)]
#[test]
fn window_close_requests_preserve_the_title_window_policy() {
    let alt_f4 = (wm::SC_CLOSE | 2) as usize;
    assert!(close_request(wm::WM_SYSCOMMAND, alt_f4, true).is_some());
    assert!(close_request(wm::WM_SYSCOMMAND, alt_f4, false).is_some());
    assert!(close_request(wm::WM_CLOSE, 0, true).is_some());
    assert_eq!(close_request(wm::WM_CLOSE, 0, false), None);
    assert_eq!(close_request(wm::WM_SYSCOMMAND, wm::SC_KEYMENU as usize, true), None);
}

static ENDING: AtomicBool = AtomicBool::new(false);

/// Whether shutdown has begun, including the suspend callbacks.
pub fn title_ending() -> bool {
    ENDING.load(Ordering::Acquire)
}

/// Suspends the title as the console does when it ends it, runs `then`
/// (once), then ends the process. Returns at once; later calls do nothing.
pub(crate) fn end_title(why: &'static str, then: Box<dyn FnOnce() + Send>) {
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    tracing::info!("title: constraining then suspending ({why})");
    // Whoever comes first (the routines or the deadline) runs `then`; the
    // other waits for it, so the process never ends halfway through.
    let then = std::sync::Arc::new(Mutex::new(Some(then)));
    let finish = move |how: &str| {
        let mut then = then.lock().unwrap_or_else(|e| e.into_inner());
        larp_core::logging::drain_frame_reports();
        // `LARP_PROFILE_CPU`: the whole run's report, before the other threads end.
        larp_gpu::prof::finish();
        tracing::info!("title: ending ({how})");
        if let Some(then) = then.take() {
            then();
        }
        end();
    };
    let late = finish.clone();
    // Not on the calling thread: titles hand the suspend to their window
    // thread and wait for it inside the routine.
    std::thread::spawn(move || {
        larp_tracy::thread_name("larp: title suspend routines");
        super::placement::title_thread();
        constrain_then_suspend(&CONSTRAINED, &ROUTINES);
        finish("suspended");
    });
    std::thread::spawn(move || {
        std::thread::sleep(SUSPEND_DEADLINE);
        late("did not finish suspending in time");
    });
    // The last word: the process ends by this time whatever holds the steps above (`then`, or
    // [`end`]'s cleanup waiting on a lock a stuck thread keeps). A process left running with the
    // game's window gone kept the launcher saying the game was open (Clancy 1.7.2).
    std::thread::spawn(|| {
        larp_tracy::thread_name("larp: end deadline");
        std::thread::sleep(SUSPEND_DEADLINE + END_DEADLINE);
        tracing::warn!(
            seconds = (SUSPEND_DEADLINE + END_DEADLINE).as_secs(),
            "title: still running after the end began; the process is ended now"
        );
        // SAFETY: ends this process.
        unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    });
}

/// How long [`end`]'s cleanup may take, and the end as a whole after the suspend's deadline.
const CLEANUP_DEADLINE: Duration = Duration::from_secs(5);
const END_DEADLINE: Duration = Duration::from_secs(14);

/// Set in the environment of a relaunched `larp`: an inherited handle
/// of the process it replaces.
const RELAUNCHED_FROM: &str = "LARP_RELAUNCHED_FROM";

/// Set like [`RELAUNCHED_FROM`] by a restart from the layer's menu. Its own
/// name, so it is not read as the title having relaunched itself.
const RESTARTED_FROM: &str = "LARP_RESTARTED_FROM";

/// For a restart from the layer's menu: the process `command` starts waits
/// until this one has ended ([`wait_for_previous`]).
pub(crate) fn wait_for_us(command: &mut std::process::Command) {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    let mut me: HANDLE = std::ptr::null_mut();
    // SAFETY: an inheritable duplicate of our own process handle. It goes
    // with the process, which ends right after the new one is started.
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentProcess(),
            GetCurrentProcess(),
            &mut me,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0;
    if duplicated {
        command.env(RESTARTED_FROM, (me as usize).to_string());
    }
}

/// Ends this process at once, as [`end`] does: no exit handlers run beside
/// the title's threads, which are still at work.
pub(crate) fn end_for_restart() -> ! {
    use std::io::Write;
    if !super::xgamesave::drain_submissions(CLEANUP_DEADLINE) {
        tracing::warn!("title: a game save did not finish before restart");
    }
    let _ = std::io::stdout().flush();
    // SAFETY: ends this process.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    // (Not reached.)
    std::process::exit(0)
}

/// Starts `larp` again with `args` (after the title has suspended); the
/// new process waits until this one has ended.
pub(crate) fn relaunch(args: Vec<std::ffi::OsString>) {
    use windows_sys::Win32::Foundation::{
        CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE,
    };
    let mut me: HANDLE = std::ptr::null_mut();
    // SAFETY: an inheritable duplicate of our own process handle.
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentProcess(),
            GetCurrentProcess(),
            &mut me,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0;
    let spawned = std::env::current_exe().and_then(|exe| {
        let mut command = std::process::Command::new(exe);
        command.args(&args);
        if duplicated {
            command.env(RELAUNCHED_FROM, (me as usize).to_string());
        }
        command.spawn()
    });
    match spawned {
        Ok(child) => tracing::info!(pid = child.id(), ?args, "relaunch: started"),
        Err(e) => tracing::warn!(%e, "relaunch: failed, the title just ends"),
    }
    if duplicated && !me.is_null() {
        // Our duplicate: the child has its own inherited copy by now (or
        // never started), so this process's handle goes back.
        // SAFETY: a handle `DuplicateHandle` made for us above.
        unsafe { CloseHandle(me) };
    }
}

/// In a relaunched `larp`: waits (30 s at most) for the process it
/// replaces to be gone, so the two never share the title's files.
pub fn wait_for_previous() {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let Some((var, handle)) = [RELAUNCHED_FROM, RESTARTED_FROM]
        .into_iter()
        .find_map(|var| Some((var, std::env::var(var).ok()?.parse::<usize>().ok()?)))
    else {
        return;
    };
    // SAFETY: removing our own variable before any other thread reads it.
    unsafe { std::env::remove_var(var) };
    let handle = handle as HANDLE;
    // SAFETY: the inherited process handle the previous process gave us.
    unsafe {
        WaitForSingleObject(handle, 30_000);
        CloseHandle(handle);
    }
}

fn end() {
    // The cleanup on a thread of its own, for [`CLEANUP_DEADLINE`] at most: a step that waits for
    // ever (a lock a stuck thread keeps) no longer keeps the process alive; which step it was is said.
    let step = std::sync::Arc::new(Mutex::new("finishing game saves"));
    let cleanup_step = step.clone();
    let (done, finished) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        larp_tracy::thread_name("larp: end cleanup");
        if !super::xgamesave::drain_submissions(CLEANUP_DEADLINE) {
            tracing::warn!("title: a game save did not finish during shutdown");
        }
        *cleanup_step.lock().unwrap_or_else(|e| e.into_inner()) = "saving the pipeline cache";
        crate::playtime::checkpoint();
        crate::impulse::stop();
        // Compiled host pipelines kept for the next run.
        larp_gpu::pipeline::save_pipeline_cache();
        let _ = done.send(());
    });
    if finished.recv_timeout(CLEANUP_DEADLINE).is_err() {
        let step = *step.lock().unwrap_or_else(|e| e.into_inner());
        tracing::warn!(
            step,
            seconds = CLEANUP_DEADLINE.as_secs(),
            "title: the end's cleanup did not finish; the process is ended without it"
        );
    }
    // SAFETY: ends this process, as the console ends a suspended title.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "lifecycle",
        dlls: &[
            "api-ms-win-core-psm-appnotify-*",
            "ext-ms-win-rtcore-ntuser-window-*",
        ],
        exports: vec![
            hle_export!(RegisterAppStateChangeNotification),
            hle_export!(UnregisterAppStateChangeNotification),
            hle_export!(RegisterAppConstrainedChangeNotification),
            hle_export!(UnregisterAppConstrainedChangeNotification),
            hle_export!(CreateWindowExW),
            hle_export!(CreateWindowExA),
        ],
    }
}
