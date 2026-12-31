use std::sync::atomic::{AtomicBool, Ordering};

static LOOPBACK_ONLY: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug)]
pub struct Interface {
    pub name: String,
    pub loopback: bool,
    pub up: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkIsolation {
    Namespace,
    Filtered,
    AlreadyLoopbackOnly,
}

pub fn interfaces() -> Result<Vec<Interface>, String> {
    Ok(vec![Interface {
        name: "Loopback".to_owned(),
        loopback: true,
        up: true,
    }])
}

pub fn is_loopback_only() -> Result<bool, String> {
    Ok(LOOPBACK_ONLY.load(Ordering::Acquire))
}

pub fn loopback_is_up() -> Result<bool, String> {
    Ok(true)
}

pub fn bring_loopback_up() -> Result<(), String> {
    Ok(())
}

/// On Windows there is no unprivileged network namespace; mark loopback-only mode
/// so `pengvin-win32::winsock` refuses all non-loopback connections.
pub fn isolate_loopback_only() -> Result<NetworkIsolation, String> {
    LOOPBACK_ONLY.store(true, Ordering::Release);
    Ok(NetworkIsolation::Filtered)
}
