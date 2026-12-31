use std::io::{ErrorKind, Write};
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Child;
use std::process::{Command, Output, Stdio};
#[cfg(unix)]
use std::time::{Duration, Instant};

use pengvin_core::paths;
use pengvin_linux::priority::{FOLDERS, socket};

use crate::run::nouveau::refused;
use crate::setup::tool;

static PROGRAM: &[u8] = include_bytes!("../../pengvin-priority/signed/pengvin-priority");
const INSTALLED: &str = "usr/local/libexec/pengvin-priority";
const SIGNATURE: usize = 64;
const LAUNCHERS: &str = "etc/pengvin-priority";
const PKEXEC: &str = "/usr/bin/pkexec";
const FIRST: &str = r#"set -eu
umask 022
mkdir -p /usr/local/libexec
folder=$(mktemp -d /usr/local/libexec/.pengvin-priority.XXXXXX)
trap 'rm -rf "$folder"' EXIT
head -c 16777216 -- "$1" >"$folder/program"
if ! printf '%s  %s\n' "$2" "$folder/program" | sha256sum --check --status; then
  echo 'Another program changed the file.' >&2
  exit 1
fi
chmod 700 "$folder/program"
shift 2
"$folder/program" "$@""#;
const DISMISSED: i32 = 126;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Missing,
    Off,
    On,
    Old,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    pub other: Option<String>,
    /// Whether `other` is managed by `scx_loader` or `scx.service` and will be paused while playing.
    pub pauses: bool,
}

pub fn docks() -> bool {
    std::fs::read_to_string("/sys/class/dmi/id/board_name").is_ok_and(|board| board.trim() == "RC73XA")
}

fn bundled() -> u32 {
    let release = PROGRAM.len().checked_sub(SIGNATURE).and_then(|end| PROGRAM[..end].last_chunk());
    release.map_or(0, |release| u32::from_le_bytes(*release))
}

fn launcher() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let versions = crate::install::versions().canonicalize().ok();
    Some(versions.filter(|versions| exe.parent().and_then(Path::parent) == Some(versions)).unwrap_or(exe))
}

fn user() -> String {
    #[cfg(unix)]
    return unsafe { libc::getuid() }.to_string();
    #[cfg(windows)]
    String::new()
}

fn known(host: &Path) -> bool {
    let list = host.join(LAUNCHERS).join(user());
    let known = std::fs::read_to_string(list).unwrap_or_default();
    launcher().is_some_and(|launcher| known.lines().any(|known| Path::new(known) == launcher))
}

fn installed(host: &Path) -> Option<u32> {
    let output = Command::new(host.join(INSTALLED)).arg("version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let said = String::from_utf8(output.stdout).ok()?;
    said.strip_prefix("release ")?.split_whitespace().next()?.parse().ok()
}

fn listens() -> bool {
    FOLDERS.iter().any(|folder| socket(folder).exists())
}

fn other() -> Option<String> {
    let named = std::fs::read_to_string("/sys/kernel/sched_ext/root/ops").ok()?;
    let short = named.trim().split('_').next().filter(|name| !name.is_empty() && *name != "pengvin")?;
    Some(format!("scx_{short}"))
}

#[cfg(unix)]
fn run_bounded(mut command: Command, timeout: Duration) -> Option<(std::process::ExitStatus, Vec<u8>)> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + timeout;
    let kill_reap = |child: &mut Child| {
        let pgid = child.id() as libc::pid_t;
        if pgid > 0 {
            // SAFETY: child was spawned with `process_group(0)`.
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    let mut stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            kill_reap(&mut child);
            return None;
        }
    };
    let fd = stdout.as_raw_fd();
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            drop(stdout);
            kill_reap(&mut child);
            return None;
        }
        let timeout_ms = remaining.as_millis().min(i32::MAX as u128).max(1) as libc::c_int;
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: `pfd` points to a valid single `pollfd`.
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if ready == 0 {
            drop(stdout);
            kill_reap(&mut child);
            return None;
        }
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                continue;
            }
            drop(stdout);
            kill_reap(&mut child);
            return None;
        }
        match stdout.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                bytes.extend_from_slice(&chunk[..n]);
                if bytes.len() >= 4096 {
                    break;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => {
                drop(stdout);
                kill_reap(&mut child);
                return None;
            }
        }
    }
    drop(stdout);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some((status, bytes)),
            Err(_) => return None,
            Ok(None) if Instant::now() >= deadline => {
                kill_reap(&mut child);
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

#[cfg(windows)]
fn managed_scx() -> bool {
    false
}

#[cfg(unix)]
fn managed_scx() -> bool {
    const TIMEOUT: Duration = Duration::from_secs(1);
    let mut busctl = tool::on_host("busctl");
    busctl.args([
        "--auto-start=no",
        "--",
        "get-property",
        "org.scx.Loader",
        "/org/scx/Loader",
        "org.scx.Loader",
        "CurrentScheduler",
        "SchedulerMode",
        "CurrentSchedulerArgs",
    ]);
    let loader = run_bounded(busctl, TIMEOUT)
        .filter(|(status, _)| status.success())
        .is_some_and(|(_, out)| {
            let text = String::from_utf8_lossy(&out);
            let mut lines = text.lines();
            let name = lines
                .next()
                .and_then(|line| line.trim().strip_prefix("s \""))
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or("");
            let has_mode = lines.next().is_some_and(|line| line.trim().starts_with("u "));
            let has_args = lines.next().is_some_and(|line| line.trim().starts_with("as "));
            !name.is_empty() && name != "unknown" && has_mode && has_args
        });
    if loader {
        return true;
    }
    let mut systemctl = tool::on_host("systemctl");
    systemctl.args(["is-active", "--quiet", "scx.service"]);
    run_bounded(systemctl, TIMEOUT).is_some_and(|(status, _)| status.success())
}

pub fn status() -> Status {
    // A Linux scheduler; under Proton the host's /sys would show it as ready.
    if cfg!(windows) {
        return Status::default();
    }
    let host = tool::host();
    let ready = Path::new("/sys/kernel/sched_ext").is_dir()
        && Path::new("/sys/kernel/btf/vmlinux").is_file()
        && host.join("run/systemd/system").is_dir()
        && !host.join("etc/NIXOS").exists()
        && host.join(PKEXEC.trim_start_matches('/')).is_file();
    if !ready {
        return Status::default();
    }
    let installed_release = installed(&host);
    let state = match listens() {
        false => State::Off,
        true if installed_release.is_none() => State::Old,
        true if !known(&host) => State::Off,
        true => State::On,
    };
    let other = other();
    let supports_pause = bundled() >= 4 && (state == State::Off || installed_release.is_some_and(|v| v >= 4));
    let pauses = other.is_some() && supports_pause && managed_scx();
    Status { state, other, pauses }
}

pub enum Asked {
    Done,
    Dismissed,
    Failed(String),
}

pub fn update() {
    let host = tool::host();
    if !listens() || !known(&host) || installed(&host).is_none_or(|installed| installed >= bundled()) {
        return;
    }
    match pengvin_linux::priority::update(PROGRAM) {
        Ok(()) => tracing::info!(release = bundled(), "CPU priority: updated"),
        Err(why) => tracing::warn!(why, "CPU priority: not updated"),
    }
}

fn as_root(on: bool, launcher: &Path) -> std::io::Result<Output> {
    let host = tool::host();
    let mut command = tool::on_host(PKEXEC);
    let trusted = if on { installed(&host).is_some() } else { host.join(INSTALLED).is_file() };
    let mut copy = None;
    if trusted {
        command.arg(Path::new("/").join(INSTALLED));
    } else {
        let mut file = tempfile::Builder::new().prefix(".priority.").tempfile_in(paths::data_home())?;
        file.write_all(PROGRAM)?;
        command.args(["/bin/sh", "-c", FIRST, "pengvin-priority"]).arg(file.path()).arg(tool::sha256(PROGRAM));
        copy = Some(file);
    }
    let output = command.arg(if on { "install" } else { "remove" }).arg(user()).arg(launcher).stdin(Stdio::null()).output();
    drop(copy);
    output
}

pub fn ask(on: bool) -> Asked {
    let output = launcher().ok_or_else(|| ErrorKind::NotFound.into()).and_then(|launcher| as_root(on, &launcher));
    let output = match output {
        Ok(output) => output,
        Err(error) => return Asked::Failed(error.to_string()),
    };
    if output.status.success() {
        return Asked::Done;
    }
    let said = String::from_utf8_lossy(&output.stderr);
    tracing::warn!(status = %output.status, said = %said.trim(), "CPU priority");
    match output.status.code() {
        Some(DISMISSED) => Asked::Dismissed,
        _ => Asked::Failed(refused(&said).or(said.lines().next()).unwrap_or("It stopped without saying why.").to_owned()),
    }
}
