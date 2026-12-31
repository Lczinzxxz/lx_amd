use std::collections::BTreeMap;
use std::fs::File;
#[cfg(unix)]
use std::io::Read;
use std::io::{PipeReader, PipeWriter, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use super::RawFd;
use serde::Serialize;

use super::failure::{At, Failure};
use super::vkbasalt::{self, Filter};

#[cfg(windows)]
type OwnedHandoff = OwnedHandle;
#[cfg(unix)]
type OwnedHandoff = OwnedFd;

const DRIVER_PREFIXES: [&str; 5] = ["RADV_", "ACO_", "MESA_", "AMD_", "__GL_"];
const DRIVER_VARIABLES: [&str; 12] = [
    "VK_DRIVER_FILES",
    "VK_ICD_FILENAMES",
    "VK_ADD_DRIVER_FILES",
    "VK_INSTANCE_LAYERS",
    "VK_LOADER_DRIVERS_SELECT",
    "VK_LOADER_DRIVERS_DISABLE",
    "VK_LOADER_LAYERS_ENABLE",
    "VK_LOADER_LAYERS_DISABLE",
    "MANGOHUD",
    "MANGOHUD_CONFIG",
    "MANGOHUD_CONFIGFILE",
    "DISABLE_MANGOHUD",
];

pub fn driver_variable(key: &str) -> bool {
    DRIVER_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) || DRIVER_VARIABLES.contains(&key)
}

pub(crate) fn clear_driver_env(command: &mut Command) {
    // For Vulkan's validation layer and the like: the title keeps the caller's own `VK_*`.
    if std::env::var_os("PENGVIN_KEEP_DRIVER_ENV").is_some() {
        return;
    }
    for (key, _) in std::env::vars_os() {
        if key.to_str().is_some_and(driver_variable) {
            command.env_remove(key);
        }
    }
}

pub struct Unit {
    pub name: String,
    pub memory_mib: u64,
    pub cpu_weight: Option<u32>,
    pub swap: crate::settings::Memory,
    pub stop_within_s: Option<u32>,
    pub yields: bool,
}

pub struct Spec<H> {
    pub unit: Option<Unit>,
    pub exe: PathBuf,
    pub command: &'static str,
    pub env: BTreeMap<String, String>,
    pub handoff: H,
    pub channel: bool,
    pub inherit: Vec<RawFd>,
    pub tail: Vec<String>,
}

pub struct Prepared {
    pub command: Command,
    pub files: Vec<OwnedHandoff>,
    pub note: Option<&'static str>,
    pub channel: Option<(PipeReader, PipeWriter)>,
}

/// How long systemd may take to answer whether it limits a program's memory.
#[cfg(unix)]
const LIMIT_ANSWER: Duration = Duration::from_secs(5);

fn scope() -> Command {
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--scope", "--collect", "--quiet"]);
    command
}

#[cfg(unix)]
/// Asks systemd to limit the memory of a program that ends at once. The error is what it said.
pub fn try_limit() -> Result<(), String> {
    let mut child = scope()
        .args(["-p", "MemoryMax=64M", "--", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|why| why.to_string())?;
    let deadline = Instant::now() + LIMIT_ANSWER;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|why| why.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("no answer within {} seconds", LIMIT_ANSWER.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    if status.success() {
        return Ok(());
    }
    let mut said = Vec::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_end(&mut said);
    }
    let said = String::from_utf8_lossy(&said).split_whitespace().collect::<Vec<_>>().join(" ");
    Err(if said.is_empty() { status.to_string() } else { said })
}

#[cfg(windows)]
pub fn try_limit() -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn memfd(bytes: &[u8]) -> Result<OwnedHandoff, Failure> {
    let fd = unsafe { libc::memfd_create(c"pengvin-handoff".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()).at("memfd_create");
    }
    let mut file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    file.write_all(bytes).at("the handoff")?;
    Ok(file.into())
}

#[cfg(windows)]
fn set_inherit(handle: u64, inherit: bool) -> std::io::Result<()> {
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    unsafe extern "system" {
        fn SetHandleInformation(
            h_object: *mut std::ffi::c_void,
            dw_mask: u32,
            dw_flags: u32,
        ) -> i32;
    }
    let flags = if inherit { HANDLE_FLAG_INHERIT } else { 0 };
    if unsafe { SetHandleInformation(handle as usize as *mut std::ffi::c_void, HANDLE_FLAG_INHERIT, flags) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn memfd(bytes: &[u8]) -> Result<OwnedHandoff, Failure> {
    let mut file: File = tempfile::tempfile_in(pengvin_core::paths::temporary()).at("handoff tempfile")?;
    file.write_all(bytes).at("the handoff")?;
    Ok(file.into())
}

impl<H: Serialize> Spec<H> {
    pub fn prepare(&self) -> Result<Prepared, Failure> {
        let bytes = serde_json::to_vec(&self.handoff).map_err(|error| Failure::Tool(format!("the handoff: {error}")))?;
        let handoff = memfd(&bytes)?;
        let channel = if self.channel { Some(std::io::pipe().at("a pipe")?) } else { None };
        let mut command = match &self.unit {
            Some(unit) => {
                // A missing program would look like a child that started and died
                // because the process we spawn here is the scope manager.
                if !self.exe.try_exists().at(self.exe.display())? {
                    return Err(Failure::Tool("Restart PengVIn because its executable is no longer available.".into()));
                }
                let mut command = scope();
                command
                    .args(["--unit", &unit.name])
                    .args(["-p", &format!("MemoryMax={}M", unit.memory_mib)])
                    .args(["-p", &format!("MemorySwapMax={}M", unit.swap.mib())]);
                if let Some(weight) = unit.cpu_weight {
                    command.args(["-p", &format!("CPUWeight={weight}")]);
                }
                if let Some(seconds) = unit.stop_within_s {
                    command.args(["-p", &format!("TimeoutStopSec={seconds}")]);
                }
                if unit.yields {
                    command.args(["-p", "CPUWeight=1", "-p", "IOWeight=1"]);
                }
                command.arg("--").arg(&self.exe);
                command
            }
            _ => Command::new(&self.exe),
        };
        #[cfg(unix)]
        let handoff_id = handoff.as_raw_fd();
        #[cfg(windows)]
        let handoff_id = handoff.as_raw_handle() as usize as u64;
        command.arg(self.command).arg("--handoff-fd").arg(handoff_id.to_string());
        let mut inherited: Vec<RawFd> = vec![handoff_id];
        inherited.extend(&self.inherit);
        if let Some((reader, writer)) = &channel {
            #[cfg(unix)]
            let writer_id = writer.as_raw_fd();
            #[cfg(windows)]
            let writer_id = {
                let _ = set_inherit(reader.as_raw_handle() as usize as u64, false);
                writer.as_raw_handle() as usize as u64
            };
            #[cfg(unix)]
            let _ = reader;
            command.arg("--channel-fd").arg(writer_id.to_string());
            inherited.push(writer_id);
        }
        if !self.tail.is_empty() {
            command.arg("--").args(&self.tail);
        }
        clear_driver_env(&mut command);
        command.envs(&self.env).stdin(Stdio::null());
        #[cfg(unix)]
        let (files, note) = {
            command.process_group(0);
            let mut files = vec![handoff];
            let mut note = None;
            if self.command == "title" && let Some(filter) = vkbasalt::filtered(&self.env) {
                match filter {
                    Filter::Disable => {
                        command.env_remove("ENABLE_VKBASALT");
                    }
                    Filter::Keep(config) => {
                        let file = memfd(config.as_bytes())?;
                        inherited.push(file.as_raw_fd());
                        command.env("VKBASALT_CONFIG_FILE", format!("/proc/self/fd/{}", file.as_raw_fd()));
                        files.push(file);
                    }
                }
                note = Some("Missing vkBasalt effects will be skipped.");
            }
            unsafe {
                command.pre_exec(move || {
                    for fd in &inherited {
                        if libc::fcntl(*fd, libc::F_SETFD, 0) < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
            (files, note)
        };
        #[cfg(windows)]
        let (files, note) = {
            for handle in &inherited {
                set_inherit(*handle, true).at("inheritable handle")?;
            }
            (vec![handoff], None)
        };
        Ok(Prepared { command, files, note, channel })
    }
}

pub fn shown(command: &Command) -> String {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|part| part.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}
