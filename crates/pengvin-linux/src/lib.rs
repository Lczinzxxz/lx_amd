#![warn(clippy::undocumented_unsafe_blocks)]

#[cfg(unix)]
pub type BackingHandle = std::os::fd::RawFd;
#[cfg(windows)]
pub type BackingHandle = isize;

#[cfg(windows)]
pub mod winapi;

pub mod copies;
#[cfg(not(windows))]
pub mod clock;
#[cfg(windows)]
#[path = "page_file_windows.rs"]
pub mod page_file;
#[cfg(windows)]
#[path = "gap_windows.rs"]
pub mod gap;
#[cfg(windows)]
#[path = "fair_windows.rs"]
pub mod fair;
#[cfg(windows)]
#[path = "clock_windows.rs"]
pub mod clock;

#[cfg(not(windows))]
pub mod cpu;
#[cfg(windows)]
#[path = "cpu_windows.rs"]
pub mod cpu;

#[cfg(not(windows))]
pub mod crash;
#[cfg(windows)]
#[path = "crash_windows.rs"]
pub mod crash;

#[cfg(not(windows))]
pub mod drm;
#[cfg(windows)]
#[path = "drm_windows.rs"]
pub mod drm;

#[cfg(not(windows))]
pub mod fault;
pub mod file_at;
#[cfg(windows)]
#[path = "fault_windows.rs"]
pub mod fault;

#[cfg(not(windows))]
pub mod futex;
#[cfg(windows)]
#[path = "futex_windows.rs"]
pub mod futex;
pub mod host_fetch;
#[cfg(not(windows))]
pub mod host_sockets;
#[cfg(windows)]
#[path = "host_sockets_windows.rs"]
pub mod host_sockets;
#[cfg(not(windows))]
pub mod input;
#[cfg(windows)]
#[path = "input_windows.rs"]
pub mod input;

#[cfg(not(windows))]
pub mod mem;
#[cfg(windows)]
#[path = "mem_windows.rs"]
pub mod mem;

#[cfg(not(windows))]
pub mod net;
#[cfg(windows)]
#[path = "net_windows.rs"]
pub mod net;

#[cfg(not(windows))]
pub mod priority;
#[cfg(windows)]
#[path = "priority_windows.rs"]
pub mod priority;

#[cfg(not(windows))]
pub mod programs;
#[cfg(unix)]
pub mod region;
#[cfg(windows)]
#[path = "region_windows.rs"]
pub mod region;
#[cfg(windows)]
#[path = "programs_windows.rs"]
pub mod programs;

#[cfg(not(windows))]
pub mod sys;
#[cfg(windows)]
#[path = "sys_windows.rs"]
pub mod sys;

#[cfg(not(windows))]
pub mod thread;
#[cfg(windows)]
#[path = "thread_windows.rs"]
pub mod thread;

pub mod title;
pub mod title_wait;
pub mod wait;

#[cfg(not(windows))]
pub mod watchpoint;
#[cfg(windows)]
#[path = "watchpoint_windows.rs"]
pub mod watchpoint;

pub mod work_pool;
