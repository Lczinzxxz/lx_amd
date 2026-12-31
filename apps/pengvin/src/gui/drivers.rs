use std::path::{Path, PathBuf};

use crate::run::driver;

/// Where glvnd looks for EGL's drivers, NixOS's folder first.
const EGL_VENDORS: [&str; 3] =
    ["/run/opengl-driver/share/glvnd/egl_vendor.d", "/etc/glvnd/egl_vendor.d", "/usr/share/glvnd/egl_vendor.d"];

fn mesa_egl() -> Option<PathBuf> {
    EGL_VENDORS
        .iter()
        .flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .find(|file| std::fs::read_to_string(file).is_ok_and(|vendor| vendor.contains("libEGL_mesa")))
}

/// The variables that keep NVIDIA's Vulkan and EGL drivers out of this process. Drop it once the window has its
/// drivers, so that what the launcher starts gets the player's own environment.
pub(super) struct LeftOut(Vec<&'static str>);

/// With Nouveau on the card, NVIDIA's drivers only try to load their kernel modules, again for each window that opens.
/// Call before the process has threads of its own work.
pub(super) fn leave_nvidia_out() -> LeftOut {
    let mut set = Vec::new();
    let drivers: Vec<_> = driver::gpus().iter().filter_map(driver::kernel_driver).collect();
    let runs = |name: &str| drivers.iter().any(|driver| driver == name);
    if !runs("nouveau") || runs("nvidia") {
        return LeftOut(set);
    }
    let free = |names: &[&str]| names.iter().all(|name| std::env::var_os(name).is_none());
    let mut leave = |name: &'static str, value: &Path| {
        // SAFETY: the only other thread writes the log and does not read the environment.
        unsafe { std::env::set_var(name, value) };
        set.push(name);
    };
    if free(&["VK_DRIVER_FILES", "VK_ICD_FILENAMES", "VK_LOADER_DRIVERS_SELECT", "VK_LOADER_DRIVERS_DISABLE"]) {
        leave("VK_LOADER_DRIVERS_DISABLE", Path::new("*nvidia*"));
    }
    if free(&["__EGL_VENDOR_LIBRARY_FILENAMES", "__EGL_VENDOR_LIBRARY_DIRS"]) && let Some(mesa) = mesa_egl() {
        leave("__EGL_VENDOR_LIBRARY_FILENAMES", &mesa);
    }
    LeftOut(set)
}

impl Drop for LeftOut {
    fn drop(&mut self) {
        for name in &self.0 {
            // SAFETY: glibc only moves the entries within the list and frees none, for a thread reading meanwhile.
            unsafe { std::env::remove_var(name) };
        }
    }
}
