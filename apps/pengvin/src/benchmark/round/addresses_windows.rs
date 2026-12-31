//! NVK's address notes read a Linux kernel log; Windows has neither. The same names as `addresses.rs`.

use std::fs::File;

pub(super) fn open() -> Option<File> {
    None
}

pub(super) fn share(_file: &File) -> (u32, i32) {
    (std::process::id(), -1)
}

pub(super) fn watch(_pair: (u32, i32)) {}

pub(super) fn describe(_file: &File, _lines: &[(Option<f64>, String)]) -> Vec<String> {
    Vec::new()
}
