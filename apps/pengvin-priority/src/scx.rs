use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const SCHED_EXT_STATE: &str = "/sys/kernel/sched_ext/state";
const SCHED_EXT_OPS: &str = "/sys/kernel/sched_ext/root/ops";
const SCX_LOADER_DEST: &str = "org.scx.Loader";
const SCX_LOADER_PATH: &str = "/org/scx/Loader";
const SCX_LOADER_IFACE: &str = "org.scx.Loader";
const LOADER_MARK: &str = "scx-loader";
const SERVICE_MARK: &str = "scx-service";
const MARK_PENDING: &str = "pending";
const MARK_PAUSED: &str = "paused";
const QUERY_TIMEOUT: Duration = Duration::from_secs(1);
const SWITCH_TIMEOUT: Duration = Duration::from_secs(3);
const DETACH_WAIT: Duration = Duration::from_millis(1500);
const ATTACH_WAIT: Duration = Duration::from_secs(3);
const RESTORE_ATTEMPTS: usize = 3;
const RESTORE_RETRY_DELAY: Duration = Duration::from_millis(300);
const WATCH_POLL_MS: libc::c_int = 500;
const WATCH_PAUSED_TICKS: u32 = 4;
const CMD_RESTORE_NOW: u8 = b'R';
const CMD_WATCH: u8 = b'W';

fn runtime_dir() -> Option<PathBuf> {
    std::env::var_os("RUNTIME_DIRECTORY").map(PathBuf::from)
}

fn sched_ext_state() -> Option<String> {
    fs::read_to_string(SCHED_EXT_STATE).ok().map(|s| s.trim().to_owned())
}

fn sched_ext_ops() -> Option<String> {
    fs::read_to_string(SCHED_EXT_OPS).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn sched_ext_enabled() -> bool {
    sched_ext_state().as_deref() == Some("enabled")
}

fn sched_ext_disabled() -> bool {
    sched_ext_state().as_deref() == Some("disabled")
}

fn pengvin_active() -> bool {
    sched_ext_ops().is_some_and(|s| s.starts_with("pengvin"))
}

fn wait_disabled(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if sched_ext_disabled() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_attached(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if sched_ext_enabled() && !pengvin_active() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_enabled_other(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match sched_ext_state().as_deref() {
            Some("enabled") => return !pengvin_active(),
            Some("enabling") => {}
            _ => return false,
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn kill_and_reap(child: &mut Child) {
    let pgid = child.id() as libc::pid_t;
    if pgid > 0 {
        // SAFETY: helper children are spawned with `process_group(0)`, so `-pgid` targets only their group.
        unsafe { libc::kill(-pgid, libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_bounded(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Err(_) => return None,
            Ok(None) if Instant::now() >= deadline => {
                kill_and_reap(child);
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn read_pipe_bounded<R: Read + AsRawFd>(
    reader: &mut R,
    deadline: Instant,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let fd = reader.as_raw_fd();
    let mut out = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let timeout_ms = remaining.as_millis().min(i32::MAX as u128).max(1) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` points to a valid single `pollfd` struct.
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if ready == 0 {
            return None;
        }
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return None;
        }
        let limit = chunk.len().min(max_bytes.saturating_sub(out.len()));
        if limit == 0 {
            return Some(out);
        }
        match reader.read(&mut chunk[..limit]) {
            Ok(0) => return Some(out),
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                if out.len() >= max_bytes {
                    return Some(out);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
}

enum Run {
    Exited(ExitStatus, Vec<u8>),
    TimedOut,
    Failed,
}

fn run_bounded(program: &str, args: &[&str], timeout: Duration) -> Run {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let Ok(mut child) = command.spawn() else {
        return Run::Failed;
    };
    let deadline = Instant::now() + timeout;
    let Some(mut stdout) = child.stdout.take() else {
        kill_and_reap(&mut child);
        return Run::Failed;
    };
    let Some(bytes) = read_pipe_bounded(&mut stdout, deadline, 16 * 1024) else {
        drop(stdout);
        kill_and_reap(&mut child);
        return Run::TimedOut;
    };
    drop(stdout);
    match wait_bounded(&mut child, deadline) {
        Some(status) => Run::Exited(status, bytes),
        None => Run::TimedOut,
    }
}

fn parse_quoted(input: &str) -> Option<(String, &str)> {
    let rest = input.strip_prefix('"')?;
    let mut out = Vec::new();
    let mut chars = rest.char_indices();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '"' => return Some((String::from_utf8(out).ok()?, &rest[idx + 1..])),
            '\\' => {
                let (_, esc) = chars.next()?;
                match esc {
                    '\\' => out.push(b'\\'),
                    '"' => out.push(b'"'),
                    'n' => out.push(b'\n'),
                    'r' => out.push(b'\r'),
                    't' => out.push(b'\t'),
                    'x' => {
                        let (_, h1) = chars.next()?;
                        let (_, h2) = chars.next()?;
                        let byte = u8::from_str_radix(&format!("{h1}{h2}"), 16).ok()?;
                        out.push(byte);
                    }
                    other => {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
                    }
                }
            }
            other => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    None
}

fn parse_string_prop(text: &str) -> Option<String> {
    let body = text.trim().strip_prefix("s ")?;
    let (value, tail) = parse_quoted(body)?;
    tail.trim().is_empty().then_some(value)
}

fn parse_u32_prop(text: &str) -> Option<u32> {
    text.trim().strip_prefix("u ")?.trim().parse().ok()
}

fn parse_string_array_prop(text: &str) -> Option<Vec<String>> {
    let body = text.trim().strip_prefix("as ")?.trim_start();
    let (count_str, mut rest) = match body.split_once(char::is_whitespace) {
        Some((c, r)) => (c, r),
        None => (body, ""),
    };
    let count: usize = count_str.parse().ok()?;
    let mut items = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        rest = rest.trim_start();
        let (item, next) = parse_quoted(rest)?;
        items.push(item);
        rest = next;
    }
    rest.trim().is_empty().then_some(items)
}

fn write_marker(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let fresh = path.with_extension(format!("{}.new", std::process::id()));
    fs::write(&fresh, bytes)
        .and_then(|()| fs::rename(&fresh, path))
        .map_err(|error| {
            let _ = fs::remove_file(&fresh);
            format!("{}: {error}", path.display())
        })
}

fn loader_property(prop: &str) -> Option<String> {
    match run_bounded(
        "busctl",
        &["--auto-start=no", "--", "get-property", SCX_LOADER_DEST, SCX_LOADER_PATH, SCX_LOADER_IFACE, prop],
        QUERY_TIMEOUT,
    ) {
        Run::Exited(status, bytes) if status.success() => Some(String::from_utf8_lossy(&bytes).into_owned()),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    /// No managed scheduler was paused (none running or unmanaged).
    None,
    /// A managed scheduler was detected, but could not be safely paused (left running).
    Aborted,
    /// A managed scheduler was paused and detached; marker is saved for restore.
    Paused,
    /// A stop request was issued, but the scheduler did not detach before the deadline;
    /// marker is preserved so `ExecStopPost` can restore it if the stop completes later.
    DetachTimedOut,
}

fn build_loader_payload(state: &str, ops: &str, name: &str, mode: u32, args: &[String]) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(state.as_bytes());
    payload.push(0);
    payload.extend_from_slice(ops.as_bytes());
    payload.push(0);
    payload.extend_from_slice(name.as_bytes());
    payload.push(0);
    payload.extend_from_slice(mode.to_string().as_bytes());
    for arg in args {
        payload.push(0);
        payload.extend_from_slice(arg.as_bytes());
    }
    payload
}

fn build_service_payload(state: &str, ops: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(state.as_bytes());
    payload.push(0);
    payload.extend_from_slice(ops.as_bytes());
    payload
}

fn finish_stop(run: Run, marker: &Path, paused_payload: &[u8]) -> Pause {
    let mark_paused = || {
        let _ = write_marker(marker, paused_payload);
        Pause::Paused
    };
    match run {
        Run::Failed => {
            let _ = fs::remove_file(marker);
            Pause::Aborted
        }
        Run::Exited(status, _) if status.code().is_some_and(|code| code != 0) => {
            if wait_disabled(Duration::from_millis(200)) {
                mark_paused()
            } else if sched_ext_state().as_deref() == Some("enabled") {
                let _ = fs::remove_file(marker);
                Pause::Aborted
            } else if wait_disabled(DETACH_WAIT) {
                mark_paused()
            } else {
                Pause::DetachTimedOut
            }
        }
        // Success, signal-terminated (interrupted), or timed out: the stop request may still
        // complete asynchronously, so preserve the pending marker if detachment does not finish.
        Run::Exited(_, _) | Run::TimedOut => {
            if wait_disabled(DETACH_WAIT) {
                mark_paused()
            } else {
                Pause::DetachTimedOut
            }
        }
    }
}

fn pause_loader(dir: &Path, ops: &str) -> Pause {
    let Some(name) = loader_property("CurrentScheduler").and_then(|s| parse_string_prop(&s)) else {
        return Pause::None;
    };
    if name.is_empty() || name == "unknown" || name.contains('\0') {
        return Pause::None;
    }
    let Some(mode) = loader_property("SchedulerMode").and_then(|s| parse_u32_prop(&s)) else {
        return Pause::Aborted;
    };
    let Some(args) = loader_property("CurrentSchedulerArgs").and_then(|s| parse_string_array_prop(&s)) else {
        return Pause::Aborted;
    };
    if args.iter().any(|arg| arg.contains('\0')) {
        return Pause::Aborted;
    }

    let pending_payload = build_loader_payload(MARK_PENDING, ops, &name, mode, &args);
    let paused_payload = build_loader_payload(MARK_PAUSED, ops, &name, mode, &args);
    let marker = dir.join(LOADER_MARK);
    if write_marker(&marker, &pending_payload).is_err() {
        return Pause::Aborted;
    }
    let _ = fs::remove_file(dir.join(SERVICE_MARK));
    let run = run_bounded(
        "busctl",
        &["--auto-start=no", "--", "call", SCX_LOADER_DEST, SCX_LOADER_PATH, SCX_LOADER_IFACE, "StopScheduler"],
        SWITCH_TIMEOUT,
    );
    finish_stop(run, &marker, &paused_payload)
}

fn pause_service(dir: &Path, ops: &str) -> Pause {
    let active = matches!(
        run_bounded("systemctl", &["is-active", "--quiet", "scx.service"], QUERY_TIMEOUT),
        Run::Exited(status, _) if status.success()
    );
    if !active {
        return Pause::None;
    }
    let pending_payload = build_service_payload(MARK_PENDING, ops);
    let paused_payload = build_service_payload(MARK_PAUSED, ops);
    let marker = dir.join(SERVICE_MARK);
    if write_marker(&marker, &pending_payload).is_err() {
        return Pause::Aborted;
    }
    let _ = fs::remove_file(dir.join(LOADER_MARK));
    let run = run_bounded("systemctl", &["stop", "scx.service"], SWITCH_TIMEOUT);
    finish_stop(run, &marker, &paused_payload)
}

/// Returns `true` if a recovery marker is currently saved in `$RUNTIME_DIRECTORY`.
pub fn has_marker() -> bool {
    let Some(dir) = runtime_dir() else {
        return false;
    };
    dir.join(LOADER_MARK).exists() || dir.join(SERVICE_MARK).exists()
}

/// If another managed `sched_ext` scheduler (`scx_loader` or `scx.service`) is currently active,
/// records its state in `$RUNTIME_DIRECTORY` and pauses it so `pengvin-priority` can attach.
pub fn pause() -> Pause {
    if !sched_ext_enabled() || pengvin_active() {
        return Pause::None;
    }
    let Some(dir) = runtime_dir() else {
        return Pause::None;
    };
    let Some(ops) = sched_ext_ops().filter(|s| !s.contains('\0')) else {
        return Pause::Aborted;
    };
    match pause_loader(&dir, &ops) {
        Pause::None => pause_service(&dir, &ops),
        other => other,
    }
}

struct LoaderMark<'a> {
    pending: bool,
    ops: &'a str,
    name: &'a str,
    mode: u32,
    extra: Vec<&'a str>,
}

fn parse_marker_state(s: &str) -> Result<bool, String> {
    match s {
        MARK_PENDING => Ok(true),
        MARK_PAUSED => Ok(false),
        _ => Err("invalid saved scheduler marker state".into()),
    }
}

fn parse_loader_marker(bytes: &[u8]) -> Result<LoaderMark<'_>, String> {
    let mut parts = bytes.split(|&b| b == 0);
    let state = std::str::from_utf8(parts.next().unwrap_or_default()).map_err(|e| e.to_string())?;
    let pending = parse_marker_state(state)?;
    let ops = std::str::from_utf8(parts.next().unwrap_or_default()).map_err(|e| e.to_string())?;
    let name = std::str::from_utf8(parts.next().unwrap_or_default()).map_err(|e| e.to_string())?;
    let mode_str = std::str::from_utf8(parts.next().unwrap_or_default()).map_err(|e| e.to_string())?;
    let mode: u32 = mode_str.parse().map_err(|_| "invalid saved scx_loader mode".to_owned())?;
    if ops.is_empty() || name.is_empty() {
        return Err("incomplete saved scx_loader marker".into());
    }
    let mut extra = Vec::new();
    for part in parts {
        extra.push(std::str::from_utf8(part).map_err(|e| e.to_string())?);
    }
    Ok(LoaderMark { pending, ops, name, mode, extra })
}

fn parse_service_marker(bytes: &[u8]) -> Result<(bool, &str), String> {
    let mut parts = bytes.split(|&b| b == 0);
    let state = std::str::from_utf8(parts.next().unwrap_or_default()).map_err(|e| e.to_string())?;
    let pending = parse_marker_state(state)?;
    let ops = std::str::from_utf8(parts.next().unwrap_or_default()).map_err(|e| e.to_string())?;
    if ops.is_empty() {
        return Err("incomplete saved scx.service marker".into());
    }
    Ok((pending, ops))
}

fn restore_loader_once(mark: &LoaderMark<'_>) -> Result<(), String> {
    let mode_arg = mark.mode.to_string();
    let count_arg = mark.extra.len().to_string();
    let mut cmd_args: Vec<&str> = vec![
        "--",
        "call",
        SCX_LOADER_DEST,
        SCX_LOADER_PATH,
        SCX_LOADER_IFACE,
    ];
    if mark.extra.is_empty() {
        cmd_args.extend_from_slice(&["StartScheduler", "su", mark.name, &mode_arg]);
    } else {
        cmd_args.extend_from_slice(&["StartSchedulerWithArgs", "sas", mark.name, &count_arg]);
        cmd_args.extend_from_slice(&mark.extra);
    }
    let ok = matches!(
        run_bounded("busctl", &cmd_args, SWITCH_TIMEOUT),
        Run::Exited(status, _) if status.success()
    );
    if ok {
        Ok(())
    } else {
        Err(format!("could not restore {} via scx_loader", mark.name))
    }
}

fn restore_service_once() -> Result<(), String> {
    let ok = matches!(
        run_bounded("systemctl", &["start", "scx.service"], SWITCH_TIMEOUT),
        Run::Exited(status, _) if status.success()
    );
    if ok {
        Ok(())
    } else {
        Err("could not restore scx.service".into())
    }
}

fn restore_with_retries(mut attempt_restore: impl FnMut() -> Result<(), String>) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..RESTORE_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(RESTORE_RETRY_DELAY);
            match sched_ext_state().as_deref() {
                Some("enabled") if !pengvin_active() => return Ok(()),
                Some("enabling") if wait_enabled_other(DETACH_WAIT) => return Ok(()),
                Some("disabled") => {}
                _ if !wait_disabled(DETACH_WAIT) => {
                    return Err(if last_err.is_empty() {
                        "sched_ext did not return to disabled state for retry".into()
                    } else {
                        last_err
                    });
                }
                _ => {}
            }
        }
        match attempt_restore() {
            Ok(()) => {
                if wait_attached(ATTACH_WAIT) {
                    return Ok(());
                }
                last_err = "restored scheduler did not attach in time".into();
            }
            Err(err) => last_err = err,
        }
    }
    if (sched_ext_state().as_deref() == Some("enabled") && !pengvin_active())
        || (sched_ext_state().as_deref() == Some("enabling") && wait_enabled_other(DETACH_WAIT))
    {
        return Ok(());
    }
    Err(last_err)
}

fn handle_still_attached(pending: bool, saved_ops: &str, marker: &Path) -> Result<(), String> {
    if sched_ext_state().as_deref() != Some("enabled") || pengvin_active() {
        return Err("sched_ext did not reach disabled state; preserving recovery state".into());
    }
    if !pending {
        // The paused scheduler had already reached `disabled`, so this active scheduler was
        // started afterward (or already restored); leave it alone and clear the marker.
        let _ = fs::remove_file(marker);
        return Ok(());
    }
    if sched_ext_ops().is_some_and(|ops| ops != saved_ops) {
        // A different scheduler is attached, confirming the original scheduler already detached.
        let _ = fs::remove_file(marker);
        return Ok(());
    }
    // The same scheduler whose stop timed out is still attached; a delayed stop may still finish
    // afterward, so keep the recovery marker intact.
    Err("paused scheduler is still attached after stop timeout; preserving recovery state".into())
}

/// Restores any `scx_loader` or `scx.service` scheduler paused by [`pause`]. Safe to invoke from
/// `ExecStopPost` (`pengvin-priority closed`) as root even after a crash or `SIGKILL`.
/// Recovery markers are removed only after successful restoration or a confirmed intentional skip,
/// and `$RUNTIME_DIRECTORY` is preserved across shutdowns (`RuntimeDirectoryPreserve=yes`) so
/// unresolved recovery state survives if restoration fails.
pub fn restore() -> Result<(), String> {
    let Some(dir) = runtime_dir() else {
        return Ok(());
    };
    let loader_mark = dir.join(LOADER_MARK);
    if let Ok(bytes) = fs::read(&loader_mark) {
        let mark = parse_loader_marker(&bytes)?;
        if !wait_disabled(DETACH_WAIT) {
            return handle_still_attached(mark.pending, mark.ops, &loader_mark);
        }
        restore_with_retries(|| restore_loader_once(&mark))?;
        let _ = fs::remove_file(&loader_mark);
        return Ok(());
    }

    let service_mark = dir.join(SERVICE_MARK);
    if let Ok(bytes) = fs::read(&service_mark) {
        let (pending, ops) = parse_service_marker(&bytes)?;
        if !wait_disabled(DETACH_WAIT) {
            return handle_still_attached(pending, ops, &service_mark);
        }
        restore_with_retries(restore_service_once)?;
        let _ = fs::remove_file(&service_mark);
        return Ok(());
    }
    Ok(())
}

/// Pre-spawned root helper kept across `give_up_root()` so `serve` can trigger
/// `scx::restore()` immediately when priority becomes unavailable without tearing
/// down `Memory` protection or `Docked` power supervision.
pub struct Restorer {
    child: Option<Child>,
    tx: Option<ChildStdin>,
    triggered: bool,
}

impl Restorer {
    pub fn spawn() -> Self {
        if !has_marker() {
            return Self { child: None, tx: None, triggered: false };
        }
        let Ok(exe) = std::env::current_exe() else {
            return Self { child: None, tx: None, triggered: false };
        };
        let mut command = Command::new(exe);
        command
            .arg("restore-wait")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .process_group(0);
        match command.spawn() {
            Ok(mut child) => {
                let tx = child.stdin.take();
                Self { child: Some(child), tx, triggered: false }
            }
            Err(error) => {
                eprintln!("could not start scheduler recovery helper: {error}");
                Self { child: None, tx: None, triggered: false }
            }
        }
    }

    fn send(&mut self, cmd: u8) {
        if let Some(mut tx) = self.tx.take() {
            if tx.write_all(&[cmd]).is_ok() {
                self.triggered = true;
                // Keep the pipe open so EOF on Drop cancels any fallback watch immediately.
                self.tx = Some(tx);
            }
        }
    }

    pub fn trigger_now(&mut self) {
        self.send(CMD_RESTORE_NOW);
    }

    pub fn watch(&mut self) {
        self.send(CMD_WATCH);
    }

    pub fn reap(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                self.child = None;
                self.tx = None;
            }
        }
    }
}

impl Drop for Restorer {
    fn drop(&mut self) {
        // Close stdin first so an idle or watching helper wakes up on EOF immediately.
        self.tx.take();
        let Some(mut child) = self.child.take() else {
            return;
        };
        // Parent may already have dropped root (`nobody`), so never try to SIGKILL or
        // block indefinitely on a uid-0 child; poll `try_wait` up to a bounded deadline
        // and let systemd's cgroup teardown + ExecStopPost finish if it is still busy.
        let wait = if self.triggered {
            SWITCH_TIMEOUT + ATTACH_WAIT
        } else {
            Duration::from_millis(500)
        };
        let deadline = Instant::now() + wait;
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) if Instant::now() >= deadline => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

fn marker_state_and_ops() -> Option<(bool, String)> {
    let dir = runtime_dir()?;
    if let Ok(bytes) = fs::read(dir.join(LOADER_MARK)) {
        let mark = parse_loader_marker(&bytes).ok()?;
        return Some((mark.pending, mark.ops.to_owned()));
    }
    if let Ok(bytes) = fs::read(dir.join(SERVICE_MARK)) {
        let (pending, ops) = parse_service_marker(&bytes).ok()?;
        return Some((pending, ops.to_owned()));
    }
    None
}

fn poll_stdin_eof(timeout_ms: libc::c_int) -> bool {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: `pfd` points to a valid single `pollfd` struct.
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if ready == 0 {
            return false;
        }
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return true;
        }
        return true;
    }
}

fn watch_and_restore(mut waiting_detach: bool) -> Result<(), String> {
    let mut retry_ticks = 0u32;
    loop {
        if poll_stdin_eof(WATCH_POLL_MS) {
            return Ok(());
        }
        let Some((pending, saved_ops)) = marker_state_and_ops() else {
            return Ok(());
        };
        if pending {
            if sched_ext_disabled() {
                return restore();
            }
            if sched_ext_enabled()
                && !pengvin_active()
                && sched_ext_ops().is_some_and(|ops| ops != saved_ops)
            {
                return restore();
            }
        } else if waiting_detach {
            if sched_ext_disabled() || (sched_ext_enabled() && !pengvin_active()) {
                return restore();
            }
        } else {
            if sched_ext_enabled() && !pengvin_active() {
                return restore();
            }
            if sched_ext_disabled() {
                retry_ticks += 1;
                if retry_ticks >= WATCH_PAUSED_TICKS {
                    return restore();
                }
            } else {
                waiting_detach = true;
            }
        }
    }
}

/// Entry point for the pre-spawned root recovery helper (`pengvin-priority restore-wait`).
/// Waits silently on stdin for a 1-byte trigger from `serve`, or exits cleanly on EOF so
/// `ExecStopPost` handles shutdown recovery.
pub fn restore_wait() -> Result<(), String> {
    let mut stdin = std::io::stdin().lock();
    let mut cmd = [0u8; 1];
    let got = loop {
        match stdin.read(&mut cmd) {
            Ok(n) => break n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(()),
        }
    };
    match (got, cmd[0]) {
        (1, CMD_RESTORE_NOW) => match restore() {
            Ok(()) => Ok(()),
            Err(error) if has_marker() => {
                eprintln!("{error}");
                watch_and_restore(!sched_ext_disabled())
            }
            Err(error) => Err(error),
        },
        (1, CMD_WATCH) => watch_and_restore(!sched_ext_disabled()),
        _ => Ok(()),
    }
}
