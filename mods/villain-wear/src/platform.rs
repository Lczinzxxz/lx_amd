//! The PengVIn side of the platform interface. Shared modules (src/) call `crate::platform::*`; the Windows build
//! has the same functions in windows/src/platform.rs.


/// This thread has a game thread block (Win32 TEB / `GS:` base set), so game code may run on it.
/// Uses userspace `host.memory().win32_tid()` when available (zero kernel `arch_prctl` syscall) and caches both
/// `true` and `false` per thread.
pub(crate) fn on_game_thread() -> bool {
    thread_local! {
        static CACHED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    }
    CACHED.with(|c| {
        match c.get() {
            1 => return true,
            2 => return false,
            _ => {}
        }
        // Every Windows thread has a number and a `GS:` base: the title's is the one mods tick on.
        #[cfg(windows)]
        return crate::os::has_title_block();
        #[cfg(not(windows))]
        {
        let is_game = if let Some(h) = crate::host() {
            h.memory().win32_tid() != 0
        } else {
            crate::os::has_title_block()
        };
        c.set(if is_game { 1 } else { 2 });
        is_game
        }
    })
}

/// Where shipped asset folders are looked for, in order: the assets folder, the data folder, the mods root, the mod
/// folder.
pub(crate) fn asset_roots() -> Vec<std::path::PathBuf> {
    let mut roots = Vec::new();
    if let Some(a) = crate::assets_dir() {
        roots.push(a.clone());
    }
    if let Some(d) = crate::data_dir() {
        roots.push(d.to_path_buf());
        if let Some(r) = crate::mods_root_from_data_dir(d) {
            roots.push(r.to_path_buf());
        }
    }
    if let Some(m) = crate::mod_dir() {
        roots.push(m.to_path_buf());
    }
    roots
}


/// The title's texture override (PengVIn ABI v1.1 `host.gpu_ext().tex_*`): fur-mask zone colours and eye colours drawn
/// into the textures.
pub(crate) mod tex {
    fn gpu<T>(f: impl FnOnce(pengvin_mod::gpu::GpuExt) -> T) -> Option<T> {
        crate::host().map(|h| f(h.gpu_ext()))
    }
    pub(crate) fn enabled() -> bool {
        gpu(|g| g.tex_enabled()).unwrap_or(false)
    }
    /// The texture override draws the leads' eye colours itself (PengVIn does; Windows leaves them to `iris`).
    pub(crate) fn draws_eyes() -> bool {
        enabled()
    }
    /// Script-thread tick of the texture backend: PengVIn's runs on its own thread.
    pub(crate) fn tick() {}
    pub(crate) fn set_enabled(on: bool) {
        gpu(|g| g.tex_set_enabled(on));
    }
    /// `scope`: 0 = Lead, 1 = Global.
    pub(crate) fn set_eye_scope(scope: u8) {
        gpu(|g| g.tex_set_eye_scope(scope));
    }
    /// `lead`: 0 = Lucia, 1 = Jason.
    pub(crate) fn set_eye_colour(lead: u8, rgb: Option<[u8; 3]>) -> bool {
        gpu(|g| g.tex_set_eye_colour(lead, rgb)).unwrap_or(false)
    }
    pub(crate) fn set_player_eye(rgb: Option<[u8; 3]>) -> bool {
        gpu(|g| g.tex_set_player_eye(rgb)).unwrap_or(false)
    }
    /// The title's private eye texture, for the eye element of an added item (0: none known).
    pub(crate) fn private_eye_texture() -> u64 {
        gpu(|g| g.tex_private_eye_texture()).unwrap_or(0)
    }
    /// No shipped PengVIn draws Nose Tip or Inner Ears into a texture mask: those two are neither offered nor sent.
    pub(crate) fn draws_nose_ears() -> bool {
        false
    }
    pub(crate) fn set_mask_colours_styled(name_hash: u64, zones: [Option<[u8; 3]>; crate::mask_texture::ZONES], eye: Option<[u8; 3]>, style: u8) -> bool {
        crate::host().is_some_and(|h| crate::pengvin_mask::set_mask(h, name_hash, &zones, eye, style))
    }
    /// An add-on's BC7 texture patch for the texture named `name_hash`, drawn between `v_min` and `v_max`.
    pub(crate) fn register_custom_bc7(name_hash: u64, v_min: f32, v_max: f32, patch: crate::addon_host::Bc7PatchFn, user_data: usize) {
        // the same C signature on both sides of the add-on ABI
        let cb: pengvin_mod::gpu::CustomBc7PatchFn = unsafe { std::mem::transmute(patch) };
        gpu(|g| unsafe { g.tex_register_custom_bc7(name_hash, v_min, v_max, cb, user_data) });
    }
    /// Redraws an add-on's patched texture.
    pub(crate) fn bump_custom_bc7(name_hash: u64) -> bool {
        gpu(|g| g.tex_bump_custom_bc7(name_hash)).unwrap_or(false)
    }

}

/// The native iris patch: none on PengVIn (the texture override draws eye colours).
pub(crate) mod iris {
    /// Script-thread tick of the iris backend.
    pub(crate) fn tick() {}

    pub(crate) fn available() -> bool {
        false
    }
    pub(crate) fn set_want(_model: u64, _rgb: Option<[u8; 3]>, _is_preview: bool) {}
}

/// Add-ons on PengVIn register over the event bus (`addon_events`); there is nothing to discover on disk.
pub(crate) fn discover_addons(_data_dir: &std::path::Path) {}

/// A head blob's vertex words were rewritten in place (face_mesh). PengVIn's GPU reads the title's memory: nothing to
/// do. True = done (false would ask the caller to write again later).
pub(crate) fn mesh_written(_mem: usize, _len: usize) -> bool {
    true
}

/// An export of the library holding `addr` (an add-on's init function), or None when it has no such export.
pub(crate) fn sibling_symbol(addr: usize, name: &std::ffi::CStr) -> Option<usize> {
    crate::os::export_beside(addr, name)
}

/// A log line for PengVIn's own log.
pub(crate) fn host_log(line: &str) {
    if let Some(h) = crate::host() {
        h.log(pengvin_mod::LogLevel::Info, line);
    }
}

/// Resident set size of this process in bytes (`/proc/self/statm`).
#[cfg(unix)]
pub(crate) fn rss_bytes() -> Option<u64> {
    let pages = parse_statm_resident_pages(&std::fs::read_to_string("/proc/self/statm").ok()?)?;
    // SAFETY: sysconf has no preconditions.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    (page > 0).then(|| pages * page as u64)
}

/// CPU time (user + system, all threads) this process has used, in microseconds (`/proc/self/stat`).
#[cfg(unix)]
pub(crate) fn cpu_time_us() -> Option<u64> {
    let ticks = parse_stat_cpu_ticks(&std::fs::read_to_string("/proc/self/stat").ok()?)?;
    // SAFETY: sysconf has no preconditions.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    (hz > 0).then(|| ticks * 1_000_000 / hz as u64)
}

#[cfg(windows)]
pub(crate) use crate::os::{cpu_time_us, rss_bytes};

/// The second field of `/proc/self/statm`: resident pages.
#[cfg(any(unix, test))]
fn parse_statm_resident_pages(text: &str) -> Option<u64> {
    text.split_whitespace().nth(1)?.parse().ok()
}

/// utime + stime (clock ticks) from `/proc/self/stat`; the command name (field 2) may hold spaces and parentheses, so
/// fields are counted after the last `)`.
#[cfg(any(unix, test))]
fn parse_stat_cpu_ticks(text: &str) -> Option<u64> {
    let rest = &text[text.rfind(')')? + 1..];
    // rest starts at field 3 (state); utime is field 14, stime field 15
    let mut f = rest.split_whitespace().skip(11);
    let utime: u64 = f.next()?.parse().ok()?;
    let stime: u64 = f.next()?.parse().ok()?;
    Some(utime + stime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statm_resident_field() {
        assert_eq!(parse_statm_resident_pages("123456 7890 321 4 0 5000 0\n"), Some(7890));
        assert_eq!(parse_statm_resident_pages("1"), None);
        assert_eq!(parse_statm_resident_pages("1 x 3"), None);
    }

    #[test]
    fn stat_cpu_ticks_with_awkward_name() {
        let line = "4242 (my (odd) name) S 1 4242 4242 0 -1 4194560 100 0 0 0 150 25 0 0 20 0 8 0 12345 1000000 500 18446744073709551615";
        assert_eq!(parse_stat_cpu_ticks(line), Some(175));
        assert_eq!(parse_stat_cpu_ticks("1 (a) S 1 2"), None);
        assert_eq!(parse_stat_cpu_ticks("garbage"), None);
    }

    #[test]
    fn live_readings_exist_on_linux() {
        assert!(rss_bytes().is_some_and(|b| b > 0));
        assert!(cpu_time_us().is_some());
    }
}

/// Sends a short status toast via PengVIn's ABI v1.0 host overlay (visible even when our studio UI is closed).
pub(crate) fn host_toast(msg: &str, duration_ms: u32) {
    if let Some(h) = crate::host() {
        h.toast(msg, duration_ms);
    }
}

/// Puts `text` on the system clipboard off-thread so the UI loop never blocks waiting on `wl-copy`/`xclip`/`xsel`.
pub(crate) fn set_clipboard_text(text: &str) -> bool {
    let owned = text.to_owned();
    std::thread::Builder::new()
        .name("vw-clipboard".into())
        .spawn(move || {
            use std::io::Write;
            use std::process::{Command, Stdio};
            let tools: [(&str, &[&str]); 3] = [
                ("wl-copy", &[]),
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
            ];
            for (bin, args) in tools {
                let Ok(mut child) = Command::new(bin).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
                    continue;
                };
                let wrote = child.stdin.take().is_some_and(|mut s| s.write_all(owned.as_bytes()).is_ok());
                if wrote && wait_ok(&mut child) {
                    return;
                }
            }
        })
        .is_ok()
}

fn wait_ok(child: &mut std::process::Child) -> bool {
    for _ in 0..40 {
        match child.try_wait() {
            Ok(Some(st)) => return st.success(),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(_) => return false,
        }
    }
    let _ = child.kill();
    false
}
