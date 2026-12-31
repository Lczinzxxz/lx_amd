//! Windows only; elsewhere there is nothing to check.
#[cfg(windows)]
include!("check.rs");

#[cfg(not(windows))]
fn main() {}
