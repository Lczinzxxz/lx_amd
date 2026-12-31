//! The CPU priority service is a Linux scheduler (sched_ext); Windows has none. The same names as `priority.rs`.

use std::io::Result;
use std::path::{Path, PathBuf};

pub const FOLDERS: [&str; 0] = [];

pub struct Awaited;

pub fn await_thread(_tid: u32) -> Awaited {
    Awaited
}

pub fn is_on() -> bool {
    false
}

pub fn socket(folder: &str) -> PathBuf {
    Path::new(folder).to_path_buf()
}

pub fn update(_program: &[u8]) -> std::result::Result<(), String> {
    Err("Windows has no such scheduler".into())
}

pub fn ask(_docked: bool) -> Result<()> {
    Ok(())
}
