//! Platform entry point for the in-game LX Menu.

#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
include!("pengvin.rs");
