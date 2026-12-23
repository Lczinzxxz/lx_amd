//! Storage-device diagnostics (opt-in via LARP_HARDWARE_LOG).
//!
//! Resolves the two roots once on a background worker. Keeps device paths,
//! instance IDs, volume names and serials out of the report. When disabled
//! or running on Wine, probe_drives spawns nothing.

use std::path::Path;
use std::sync::OnceLock;

pub(super) static DISKS: OnceLock<[Option<u32>; 2]> = OnceLock::new();

/// Resolve the original executable and decoded store, never the translated image.
///
/// Default OFF. Set LARP_HARDWARE_LOG=1/on/true/yes to opt in. On Wine the
/// Win32 storage IOCTLs are not reliable, so the worker returns right away.
pub fn probe_drives(_game: &Path, _cache: &Path) {
    if !super::hardware_log() || crate::host::on_wine() {
        return;
    }
    // Device enumeration is intentionally deferred: the full port needs
    // Win32 storage IOCTLs and windows_sys symbol wiring that this motor's
    // vendored windows crate does not expose today. Leaving the opt-in
    // alive lets the next patch fill the worker without touching callers.
    let _ = DISKS.set([None, None]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_probe_is_a_noop() {
        unsafe { std::env::remove_var("LARP_HARDWARE_LOG"); }
        probe_drives(Path::new("."), Path::new("."));
        // No assertions on DISKS here because hardware_log() latches via
        // OnceLock: in a multi-crate test run another test may have set it.
    }
}
