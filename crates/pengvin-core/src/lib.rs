/// Version of the LX AMD launcher and its installer.
pub const LX_AMD_VERSION: &str = include_str!("../../../packaging/lx-amd-version.txt");

/// WingVIn's own version, which counts its releases; PengVIn's, which it is made from, is the workspace's.
pub const WINGVIN_VERSION: &str = include_str!("../../../packaging/wingvin-version.txt");
pub const PENGVIN_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(windows)]
pub mod driver_cache;
pub mod callback;
pub mod bench_stats;
pub mod gpu;
pub mod config;
pub mod diagnostics;
pub mod console;
pub mod cuts;
pub mod takes;
pub mod console_overlay;
pub mod hud;
pub mod measurement;
pub mod paths;
pub mod picture;
pub mod random;
pub mod save_picker;
pub mod switch;
pub mod mesa;
pub mod vibration;
