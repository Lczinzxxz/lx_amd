//! Native mod DLL/ASI loader and MFG Unlocker loader for `larp`.
//!
//! - `LARP_MFG_UNLOCKER=1` or `LARP_MFG_UNLOCKER_DLL=<path>`: loads MFG Unlocker (`winmm.dll`)
//!   before the D3D12 device or Streamline initializes, unlocking DLSS Frame Generation / MFG
//!   on RTX 30-series GPUs. The unlocker works only through Streamline, so without
//!   `LARP_FG_BACKEND` the Streamline backend is picked when its files are there (`fg_choice`).
//! - Built-in `mods\` loader: loads every `.dll` / `.asi` in `<larp-root>\mods`, `<exe-dir>\mods`,
//!   and `%LOCALAPPDATA%\larp\mods` (deduplicated by filename). Set `LARP_NO_MODS=1` to disable.
//! - A `winmm.dll` proxy beside `larp.exe`: `winmm.dll` is delay-loaded (`build.rs`), so it is
//!   loaded here, first, by its full path, instead of while Windows starts the process (the
//!   log and the run summary say which `winmm.dll` was loaded and from where).
//! - `LARP_HOST_NAME=<file name>` (`host_name`): the main module goes by that name while all of
//!   the above load, for mods that only start in a host program they know.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static MFG_LOADED: AtomicBool = AtomicBool::new(false);

pub fn mfg_loaded() -> bool {
    MFG_LOADED.load(Ordering::Relaxed)
}

#[cfg(windows)]
fn load_library(path: &Path) -> Result<(), u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: NUL-terminated UTF-16 path.
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() {
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn load_library(_path: &Path) -> Result<(), u32> {
    Err(0)
}

/// Whether MFG Unlocker is asked for: `LARP_MFG_UNLOCKER=1` (the
/// environment's, or the settings menu's start option) or
/// `LARP_MFG_UNLOCKER_DLL`.
fn mfg_asked() -> bool {
    std::env::var_os("LARP_MFG_UNLOCKER_DLL").is_some_and(|v| !v.is_empty())
        || std::env::var("LARP_MFG_UNLOCKER").is_ok_and(|v| v.trim() == "1")
}

/// Where MFG Unlocker's `winmm.dll` is looked for, in order:
/// `LARP_MFG_UNLOCKER_DLL` alone when set, else the `mfg` folders.
fn mfg_candidates() -> Vec<PathBuf> {
    if let Some(explicit) = std::env::var_os("LARP_MFG_UNLOCKER_DLL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        return vec![explicit];
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            candidates.push(bin_dir.join("mfg").join("winmm.dll"));
            if let Some(root) = bin_dir.parent() {
                candidates.push(root.join("mfg").join("winmm.dll"));
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        candidates.push(local.join("larp").join("mfg").join("winmm.dll"));
        candidates.push(local.join("darner").join("mfg").join("winmm.dll"));
    }
    candidates
}

/// What MFG Unlocker needs that is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Missing {
    /// Streamline's files (`larp_hle::slfg::find_runtime`).
    Streamline,
    /// The unlocker's own `winmm.dll`.
    Proxy,
    Both,
}

/// What is done about the frame generation backend at the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FgChoice {
    /// The Streamline backend is picked for the unlocker
    /// (`larp_hle::slfg::prefer`); else the backend is as without it.
    streamline: bool,
    /// What the one warning is of, if there is one.
    warn: Option<Missing>,
}

/// The frame generation backend with MFG Unlocker. The unlocker lets DLSS
/// frame generation through only once Streamline has started; on larp's own
/// NGX path it refuses every creation (`0xBAD00001`). So with the unlocker
/// asked for (`unlocker`), no backend named by the user (`backend_named`:
/// `LARP_FG_BACKEND` is set), Streamline's files found (`streamline`) and
/// the unlocker's `winmm.dll` found (`proxy`), Streamline is picked. A
/// backend the user named stands; without the unlocker nothing is done.
/// Whatever is missing is warned of once and the backend left as it was.
fn fg_choice(unlocker: bool, backend_named: bool, streamline: bool, proxy: bool) -> FgChoice {
    let leave = |warn| FgChoice { streamline: false, warn };
    if !unlocker {
        return leave(None);
    }
    if backend_named {
        // Streamline's own start says what it misses.
        return leave((!proxy).then_some(Missing::Proxy));
    }
    match (streamline, proxy) {
        (true, true) => FgChoice { streamline: true, warn: None },
        (false, true) => leave(Some(Missing::Streamline)),
        (true, false) => leave(Some(Missing::Proxy)),
        (false, false) => leave(Some(Missing::Both)),
    }
}

fn folders(paths: &[PathBuf]) -> String {
    let shown: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    if shown.is_empty() { "no folder".to_owned() } else { shown.join(", ") }
}

/// The one warning of [`fg_choice`]: each file missing, where it was looked
/// for and what follows, then what to do on a line of its own. `streamline` is what
/// `larp_hle::slfg::find_runtime` missed, `proxy` every path tried for the
/// unlocker's `winmm.dll`.
fn fg_warning(missing: Missing, streamline: Option<&larp_hle::slfg::MissingFile>, proxy: &[PathBuf]) -> String {
    let mut lines = Vec::new();
    if matches!(missing, Missing::Proxy | Missing::Both) {
        lines.push(format!(
            "MFG Unlocker: its winmm.dll was not found (looked for: {}), so it is not loaded",
            folders(proxy)
        ));
        lines.push("put it in the mfg folder beside larp.exe, or set LARP_MFG_UNLOCKER_DLL to the file".to_owned());
    }
    if matches!(missing, Missing::Streamline | Missing::Both) {
        let nowhere: &[PathBuf] = &[];
        let (file, searched) = streamline.map_or(("sl.interposer.dll", nowhere), |m| (m.file, m.searched.as_slice()));
        lines.push(format!(
            "MFG Unlocker: Streamline's {file} was not found (looked in: {}), so frame generation stays on the ngx \
             backend, where the unlocker refuses DLSS frame generation",
            folders(searched)
        ));
        lines.push(
            "put sl.interposer.dll, sl.common.dll, sl.dlss_g.dll, sl.reflex.dll and sl.pcl.dll in the streamline \
             folder beside larp.exe, or set LARP_STREAMLINE_DIR to their folder"
                .to_owned(),
        );
    }
    lines.join("\n  ")
}

/// Loads MFG Unlocker before D3D12 / Streamline initialization when
/// requested, and picks the frame generation backend it works with
/// ([`fg_choice`]).
pub fn load_mfg() {
    if !mfg_asked() {
        return;
    }
    let searched = mfg_candidates();
    let dll = searched.iter().find(|p| p.is_file()).cloned();
    let backend_named = std::env::var_os("LARP_FG_BACKEND").is_some_and(|v| !v.to_string_lossy().trim().is_empty());
    let streamline = larp_hle::slfg::find_runtime();
    let choice = fg_choice(true, backend_named, streamline.is_ok(), dll.is_some());
    if choice.streamline
        && let Ok(dir) = &streamline
    {
        larp_hle::slfg::prefer();
        tracing::info!(
            streamline = %dir.display(),
            "frame generation: Streamline backend picked for MFG Unlocker (LARP_FG_BACKEND is not set)"
        );
    }
    if let Some(missing) = choice.warn {
        tracing::warn!("{}", fg_warning(missing, streamline.as_ref().err(), &searched));
    }
    let Some(dll) = dll else { return };
    match load_library(&dll) {
        Ok(()) => {
            MFG_LOADED.store(true, Ordering::Relaxed);
            tracing::info!(path = %dll.display(), "MFG Unlocker loaded (Backspace opens its menu)");
            eprintln!("MFG Unlocker loaded ({}). Backspace opens its menu.", dll.display());
        }
        Err(code) => {
            tracing::warn!(path = %dll.display(), error = code, "MFG Unlocker failed to load");
            eprintln!("MFG Unlocker did not load (Windows error {code}): running without it.");
        }
    }
}

/// OptiScaler beside `larp.exe`, or an external unlocker the player asked
/// for: what `fgtools::plan` says is logged and OptiScaler's sentence goes to
/// the menu's frame generation status. Diagnostics only: no DLL is loaded and
/// no backend is picked here (LX keeps both on the player's explicit choice).
fn note_fg_tools() {
    let found = crate::fgtools::found();
    let unlocker = larp_hle::mfg::external_loaded();
    if found.optiscaler.is_none() && !unlocker {
        return;
    }
    if let Some((dll, ini)) = &found.optiscaler {
        tracing::info!(path = %dll.display(), ini = ini.is_some(), "OptiScaler found beside larp.exe (not part of LX)");
    }
    let backend = std::env::var("LARP_FG_BACKEND").ok().filter(|v| !v.trim().is_empty());
    let streamline = larp_hle::slfg::find_runtime();
    let plan = crate::fgtools::plan(
        found.optiscaler.as_ref().map(|(_, ini)| ini.as_ref()),
        crate::fgtools::Run {
            unlocker,
            arch: larp_hle::mfg::arch(),
            backend: backend.as_deref(),
            streamline: streamline.as_ref().map(|_| ()),
        },
    );
    for (level, line) in &plan.lines {
        match level {
            crate::fgtools::Level::Info => tracing::info!("{line}"),
            crate::fgtools::Level::Warn => tracing::warn!("{line}"),
        }
    }
    if plan.streamline && backend.is_none() {
        tracing::info!("frame generation: OptiScaler answers for DLSS-G behind Streamline; set LARP_FG_BACKEND=streamline to use it");
    }
    if let Some(note) = plan.note {
        larp_hle::mfg::set_optiscaler(note);
    }
    let other_generates = unlocker
        || found
            .optiscaler
            .as_ref()
            .and_then(|(_, ini)| ini.as_ref())
            .is_some_and(|ini| ini.route() != crate::fgtools::Route::Off);
    if other_generates {
        watch_rtss();
    }
}

/// RivaTuner's overlay hooks (`RTSSHooks64.dll`, injected by RivaTuner Statistics Server, which
/// MSI Afterburner starts) in a process where another tool's frame generation presents: a player's
/// run (RTX 4060, OptiScaler with XeSS frame generation, MFG Unlocker) faulted inside them at
/// every present of the generated frames' swap chain, the present failed and each fault left a
/// dump: the shader preparation and the game stopped there. They are injected some time after
/// the start, so they are looked for every few seconds for the first two minutes; said once.
fn watch_rtss() {
    #[cfg(windows)]
    let _ = std::thread::Builder::new().name("larp-rtss-watch".into()).spawn(|| {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let names = [wide("RTSSHooks64.dll"), wide("RTSSHooks.dll")];
        for _ in 0..40 {
            // SAFETY: a lookup of a loaded module by a null-terminated name; nothing is loaded.
            if names.iter().any(|n| !unsafe { GetModuleHandleW(n.as_ptr()) }.is_null()) {
                tracing::warn!(
                    "RivaTuner's overlay (RTSSHooks64.dll, RivaTuner Statistics Server / MSI Afterburner) is in the game \
                     together with another tool's frame generation (OptiScaler or MFG Unlocker): it has been seen to make \
                     every present of the generated frames fail and the game stop. Close RivaTuner, or set larp.exe's \
                     Application detection level to None in it"
                );
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
    });
}

/// Loads `.dll` and `.asi` mods from `<larp-root>\mods`, `<exe-dir>\mods`, and `%LOCALAPPDATA%\larp\mods`.
pub fn load_mods() {
    if std::env::var("LARP_NO_MODS").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            if let Some(root) = bin_dir.parent() {
                dirs.push(root.join("mods"));
            }
            dirs.push(bin_dir.join("mods"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        dirs.push(local.join("larp").join("mods"));
    }

    let mut seen_names: HashSet<String> = HashSet::new();
    let mut dlls: Vec<PathBuf> = Vec::new();

    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("dll") || ext.eq_ignore_ascii_case("asi")
                    })
            })
            .collect();
        found.sort();
        for path in found {
            if let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()) {
                if seen_names.insert(file_name) {
                    dlls.push(path);
                }
            }
        }
    }

    for dll in dlls {
        let name = dll
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match load_library(&dll) {
            Ok(()) => {
                tracing::info!(mod_name = %name, path = %dll.display(), "mod loaded");
                eprintln!("Mod {name} loaded ({}).", dll.display());
            }
            Err(code) => {
                tracing::warn!(mod_name = %name, path = %dll.display(), error = code, "mod failed to load");
                eprintln!("Mod {name} did not load (Windows error {code}): running without it.");
            }
        }
    }
}

/// `LX_DISCORD_RPC_DLL=<full path>`: the one DLL of the launcher's opt-in Discord presence.
/// It is loaded by that path alone, whatever `LARP_NO_MODS` says; the `mods\` folders stay as
/// they are. Only a file named `discord_rpc.dll` is taken, and not a second copy of it.
#[cfg(windows)]
fn load_discord_rpc() {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

    let Some(dll) = std::env::var_os("LX_DISCORD_RPC_DLL").filter(|v| !v.is_empty()).map(PathBuf::from) else {
        return;
    };
    let named = dll.file_name().is_some_and(|n| n.eq_ignore_ascii_case("discord_rpc.dll"));
    if !named || !dll.is_absolute() || !dll.is_file() {
        tracing::warn!(path = %dll.display(), "Discord presence: not the expected DLL, so nothing is loaded");
        return;
    }
    let name: Vec<u16> = "discord_rpc.dll\0".encode_utf16().collect();
    // SAFETY: NUL-terminated name; a lookup only.
    if !unsafe { GetModuleHandleW(name.as_ptr()) }.is_null() {
        tracing::info!("Discord presence: a discord_rpc.dll from mods is already loaded");
        return;
    }
    match load_library(&dll) {
        Ok(()) => tracing::info!(path = %dll.display(), "Discord presence loaded"),
        Err(code) => tracing::warn!(path = %dll.display(), error = code, "Discord presence failed to load"),
    }
}

/// Loads `winmm.dll` (a proxy beside `larp.exe`, else Windows' own), MFG
/// Unlocker and `mods\`, in that order. `host` (from `host_name::apply`,
/// called before anything else that can load a mod) is dropped, and the main
/// module's real name back, when they are loaded.
pub fn load_all(host: crate::host_name::Guard) {
    load_winmm(host.shown_as());
    load_mfg();
    note_fg_tools();
    load_mods();
    #[cfg(windows)]
    load_discord_rpc();
    drop(host);
}

/// The graphics hooks of `load_all` alone, for the offline pipeline preparation: it must
/// see the adapter as gameplay does, or it keeps its blobs under another identity.
/// General mods are not loaded where no title runs.
pub fn load_graphics(host: crate::host_name::Guard) {
    load_winmm(host.shown_as());
    load_mfg();
    drop(host);
}

/// Whether `path` lives under the system directory `system`. An empty
/// `system` (e.g. `GetSystemDirectoryW` failed) is unknown, so nothing
/// is classified as a system path.
fn is_system_path(path: &str, system: &str) -> bool {
    !system.is_empty() && path.to_ascii_lowercase().starts_with(&system.to_ascii_lowercase())
}

/// Loads (or finds) `winmm.dll` and says which one it is: the proxy beside
/// `larp.exe`, loaded by its full path, or Windows' own. A library loaded
/// earlier (NVIDIA's, for one) may already have pulled the proxy in.
#[cfg(windows)]
fn load_winmm(host_name: Option<&str>) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("winmm.dll")))
        .filter(|p| p.is_file());
    let name = wide("winmm.dll".as_ref());
    // SAFETY: NUL-terminated name.
    let mut module = unsafe { GetModuleHandleW(name.as_ptr()) };
    let already = !module.is_null();
    if module.is_null() {
        let target = beside.as_ref().map_or(name.clone(), |p| wide(p.as_os_str()));
        // SAFETY: NUL-terminated path or name.
        module = unsafe { LoadLibraryW(target.as_ptr()) };
    }
    if module.is_null() {
        tracing::warn!("winmm.dll did not load");
        eprintln!("mods: winmm.dll did not load.");
        return;
    }
    let mut path = [0u16; 520];
    // SAFETY: our own buffer and its length.
            let path = module_file_name_string(module, &mut path);
    let mut system = [0u16; 260];
    // SAFETY: our own buffer and its length.
    let n = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) };
    let system = String::from_utf16_lossy(&system[..n as usize]);
    let is_system = is_system_path(&path, &system);
    let kind = if is_system { "Windows' own" } else { "proxy beside larp" };
    let when = if already { "already loaded at startup" } else { "loaded now" };
    let host = host_name.map_or("real name".to_owned(), |n| format!("shown as {n}"));
    tracing::info!(path = %path, kind, when, host = %host, "winmm.dll");
    println!("mods           winmm.dll: {path} ({kind}, {when}); program {host} while it loaded");
    if is_system && beside.is_some() {
        tracing::warn!("a winmm.dll beside larp.exe exists, but Windows' own is the one loaded");
        println!("mods           winmm.dll beside larp.exe NOT in use: Windows' own was loaded first");
    }
}

#[cfg(not(windows))]
fn load_winmm(_host_name: Option<&str>) {}
/// The longest path Windows supports, in UTF-16 units: the cap for buffer growth.
const MAX_PATH_UNITS: usize = 32_768;

/// The full path of `module` as a `String`, starting with a buffer of `buf.len()` units.
/// `GetModuleFileNameW` truncates a path that does not fit and returns the buffer size (with
/// `ERROR_INSUFFICIENT_BUFFER`), so the result would silently be a cut-off path. On that, the
/// buffer is grown until the whole path fits.
#[cfg(windows)]
fn module_file_name_string(module: windows_sys::Win32::Foundation::HMODULE, buf: &mut [u16]) -> String {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;

    module_path_growing(buf, |b| {
        // SAFETY: our own buffer and its length.
        unsafe { GetModuleFileNameW(module, b.as_mut_ptr(), b.len() as u32) as usize }
    })
}

/// The retry loop behind `module_file_name_string`, with the Win32 call injected as `get`.
/// `get` fills the slice it is given and returns the units written: less than the slice length
/// on success, exactly the slice length when the path was truncated, 0 on failure.
///
/// A truncated first result is returned only if growing fails (`get` returns 0) or the path is
/// longer than `MAX_PATH_UNITS`.
#[cfg_attr(not(windows), allow(dead_code))]
fn module_path_growing(buf: &mut [u16], mut get: impl FnMut(&mut [u16]) -> usize) -> String {
    let n = get(buf);
    if n < buf.len() {
        return String::from_utf16_lossy(&buf[..n]);
    }
    // n == buf.len(): the path was cut off at the buffer size, and Windows put a NUL in the
    // buffer's last unit, which the fallback text must not keep.
    let truncated = String::from_utf16_lossy(buf).trim_end_matches('\0').to_owned();
    let mut cap = buf.len();
    while cap < MAX_PATH_UNITS {
        cap = (cap.max(1) * 2).min(MAX_PATH_UNITS);
        let mut big = vec![0u16; cap];
        let n = get(&mut big);
        if n == 0 {
            break;
        }
        if n < cap {
            return String::from_utf16_lossy(&big[..n]);
        }
    }
    truncated
}


#[cfg(test)]
mod fg_choice_tests {
    use super::*;

    const LEFT: FgChoice = FgChoice { streamline: false, warn: None };

    #[test]
    fn without_the_unlocker_nothing_is_picked_or_warned_of() {
        for backend_named in [false, true] {
            for streamline in [false, true] {
                for proxy in [false, true] {
                    assert_eq!(
                        fg_choice(false, backend_named, streamline, proxy),
                        LEFT,
                        "backend named {backend_named}, Streamline {streamline}, proxy {proxy}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_backend_the_user_named_is_never_replaced() {
        for streamline in [false, true] {
            assert_eq!(fg_choice(true, true, streamline, true), LEFT, "Streamline {streamline}");
            assert_eq!(
                fg_choice(true, true, streamline, false),
                FgChoice { streamline: false, warn: Some(Missing::Proxy) },
                "Streamline {streamline}"
            );
        }
    }

    #[test]
    fn streamline_is_picked_with_the_unlocker_when_both_are_found() {
        assert_eq!(fg_choice(true, false, true, true), FgChoice { streamline: true, warn: None });
    }

    #[test]
    fn what_is_missing_is_warned_of_and_the_backend_left() {
        assert_eq!(fg_choice(true, false, false, true), FgChoice { streamline: false, warn: Some(Missing::Streamline) });
        assert_eq!(fg_choice(true, false, true, false), FgChoice { streamline: false, warn: Some(Missing::Proxy) });
        assert_eq!(fg_choice(true, false, false, false), FgChoice { streamline: false, warn: Some(Missing::Both) });
    }

    #[test]
    fn streamline_is_picked_in_one_combination_of_sixteen() {
        let mut picked = 0;
        for bits in 0..16u32 {
            let on = |bit: u32| bits & (1 << bit) != 0;
            let choice = fg_choice(on(0), on(1), on(2), on(3));
            // Never both a pick and a warning.
            assert!(!(choice.streamline && choice.warn.is_some()), "{bits:04b}");
            picked += u32::from(choice.streamline);
        }
        assert_eq!(picked, 1);
    }

    fn missed(file: &'static str, searched: &[&str]) -> larp_hle::slfg::MissingFile {
        larp_hle::slfg::MissingFile { file, searched: searched.iter().map(PathBuf::from).collect() }
    }

    #[test]
    fn the_warning_names_the_missing_streamline_file_and_its_folders() {
        let streamline = missed("sl.interposer.dll", &[r"C:\larp\bin\streamline", r"C:\larp\bin\dlss"]);
        let text = fg_warning(Missing::Streamline, Some(&streamline), &[]);
        assert!(text.contains("Streamline's sl.interposer.dll was not found"), "{text}");
        assert!(text.contains(r"C:\larp\bin\streamline, C:\larp\bin\dlss"), "{text}");
        assert!(text.contains("LARP_STREAMLINE_DIR"), "{text}");
        assert!(!text.contains("winmm.dll"), "{text}");
        assert_eq!(text.lines().count(), 2, "{text}");
    }

    #[test]
    fn the_warning_names_a_missing_plugin_in_the_folder_found() {
        let streamline = missed("sl.dlss_g.dll", &[r"D:\sl"]);
        let text = fg_warning(Missing::Streamline, Some(&streamline), &[]);
        assert!(text.contains(r"Streamline's sl.dlss_g.dll was not found (looked in: D:\sl)"), "{text}");
    }

    #[test]
    fn the_warning_names_the_missing_proxy_and_where_it_was_looked_for() {
        let proxy = [PathBuf::from(r"C:\larp\bin\mfg\winmm.dll"), PathBuf::from(r"C:\larp\mfg\winmm.dll")];
        let text = fg_warning(Missing::Proxy, None, &proxy);
        assert!(text.contains(r"looked for: C:\larp\bin\mfg\winmm.dll, C:\larp\mfg\winmm.dll"), "{text}");
        assert!(text.contains("LARP_MFG_UNLOCKER_DLL"), "{text}");
        assert!(!text.contains("Streamline"), "{text}");
        assert_eq!(text.lines().count(), 2, "{text}");
    }

    #[test]
    fn is_system_path_classifies_the_system_dir_and_rejects_other_paths() {
        assert!(is_system_path(
            r"c:\windows\system32\winmm.dll",
            r"c:\windows\system32"
        ));
        assert!(!is_system_path(
            r"c:\games\larp\bin\winmm.dll",
            r"c:\windows\system32"
        ));
    }

    #[test]
    fn an_empty_system_directory_classifies_nothing_as_a_system_path() {
        assert!(!is_system_path(r"c:\games\larp\bin\winmm.dll", ""));
    }

    #[test]
    fn the_warning_of_both_says_each_and_what_to_do_on_indented_lines() {
        let streamline = missed("sl.interposer.dll", &[r"C:\larp\bin\streamline"]);
        let proxy = [PathBuf::from(r"C:\larp\bin\mfg\winmm.dll")];
        let text = fg_warning(Missing::Both, Some(&streamline), &proxy);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert!(lines[0].contains("winmm.dll") && lines[2].contains("Streamline's sl.interposer.dll"), "{text}");
        assert!(!lines[0].starts_with(' ') && lines[1..].iter().all(|l| l.starts_with("  ")), "{text}");
    }
}

/// How far from a hook's target MinHook looks for its trampolines
/// (`MAX_MEMORY_RANGE` in its `buffer.c`).
#[cfg(any(windows, test))]
const HOOK_REACH: usize = 0x4000_0000;

/// What `VirtualQuery` says from an address on.
#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
struct Region {
    free: bool,
    /// Where the allocation holding the address starts; unused when free.
    allocation: usize,
    /// One past the last address alike.
    end: usize,
}

/// Up to `count` free `granule`-sized addresses within MinHook's reach of every
/// address in `module` (start, one past the end): the nearest below it first,
/// then the nearest above. `query` gives `None` past the address space.
#[cfg(any(windows, test))]
fn free_near(
    module: (usize, usize),
    granule: usize,
    count: usize,
    mut query: impl FnMut(usize) -> Option<Region>,
) -> Vec<usize> {
    let (start, end) = module;
    let lowest = end.saturating_sub(HOOK_REACH).max(granule);
    let highest = start.saturating_add(HOOK_REACH);
    let mut found = Vec::new();
    let mut at = (start - start % granule).checked_sub(granule);
    while let Some(here) = at.filter(|&here| here >= lowest && found.len() < count) {
        let Some(region) = query(here) else { break };
        let from = if region.free {
            if region.end - here >= granule {
                found.push(here);
            }
            here
        } else {
            region.allocation - region.allocation % granule
        };
        at = from.checked_sub(granule);
    }
    let mut here = end.next_multiple_of(granule);
    while found.len() < count && here.saturating_add(granule) <= highest {
        let Some(region) = query(here) else { break };
        if region.free && region.end - here >= granule {
            found.push(here);
            here += granule;
        } else {
            here = region.end.max(here + 1).next_multiple_of(granule);
        }
    }
    found
}

/// Address space kept free for the story menu's overlay: its `MinHook` needs a
/// block within 1 GiB of each function it hooks, and without one near
/// `D3D12Core.dll` the menu runs without drawing (`MH_ERROR_MEMORY_ALLOC`).
#[cfg(windows)]
static OVERLAY_SPACE: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// Loads the `D3D12Core.dll` the host device will use, while the address space
/// is still empty, and reserves a few blocks beside it (and beside `dxgi.dll`,
/// if loaded). Call before the title is mapped; only with the story menu on.
#[cfg(windows)]
pub fn hold_overlay_space() {
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::Win32::System::Memory::{
        MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, VirtualAlloc, VirtualQuery,
    };

    if std::env::var_os("LX_MENU_DIR").is_none_or(|value| value.is_empty()) {
        return;
    }
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> {
        std::os::windows::ffi::OsStrExt::encode_wide(s).chain(Some(0)).collect()
    };
    let core = crate::agility::core_path().map_or(std::ptr::null_mut(), |path| {
        let path = wide(path.as_os_str());
        // SAFETY: a terminated full path to the runtime Windows would load
        // itself on the first device; it stays loaded for the process.
        unsafe {
            LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
        }
    });
    if core.is_null() {
        tracing::warn!("LX Menu: D3D12Core.dll did not load early; no overlay hook space held");
    }
    let dxgi_name = wide(std::ffi::OsStr::new("dxgi.dll"));
    // SAFETY: a terminated name; nothing is loaded.
    let dxgi = unsafe { GetModuleHandleW(dxgi_name.as_ptr()) };

    let query = |at: usize| {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: the call only writes `info`, of the size given.
        let read = unsafe { VirtualQuery(at as *const _, &mut info, std::mem::size_of_val(&info)) };
        (read != 0).then(|| Region {
            free: info.State == MEM_FREE,
            allocation: info.AllocationBase as usize,
            end: (info.BaseAddress as usize).saturating_add(info.RegionSize),
        })
    };
    let mut held = OVERLAY_SPACE.lock().unwrap_or_else(|e| e.into_inner());
    for (name, module) in [("D3D12Core.dll", core), ("dxgi.dll", dxgi)] {
        if module.is_null() {
            continue;
        }
        let base = module as usize;
        // SAFETY: a loaded image starts with its PE headers: `e_lfanew` at
        // 0x3c, and `SizeOfImage` 0x50 bytes past the signature it points at.
        let size = unsafe {
            let pe = module.cast::<u8>().add(0x3c).cast::<u32>().read_unaligned() as usize;
            module.cast::<u8>().add(pe + 0x50).cast::<u32>().read_unaligned() as usize
        };
        let before = held.len();
        // 64 KiB: the allocation granularity, and MinHook's step.
        for at in free_near((base, base + size), 0x1_0000, 8, query) {
            // SAFETY: reserves address space only, and only where it is free.
            let block = unsafe { VirtualAlloc(at as *const _, 0x1_0000, MEM_RESERVE, PAGE_NOACCESS) };
            if !block.is_null() {
                held.push(block as usize);
            }
        }
        tracing::info!(
            module = name,
            base = format_args!("{base:#x}"),
            blocks = held.len() - before,
            "LX Menu: overlay hook space held"
        );
    }
}

/// Gives the blocks of [`hold_overlay_space`] back, for the hooks about to be
/// made; nothing where none are held.
#[cfg(windows)]
pub fn release_overlay_space() {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};

    let held = std::mem::take(&mut *OVERLAY_SPACE.lock().unwrap_or_else(|e| e.into_inner()));
    if held.is_empty() {
        return;
    }
    for &at in &held {
        // SAFETY: a reservation of ours that nothing else was given.
        unsafe { VirtualFree(at as *mut _, 0, MEM_RELEASE) };
    }
    tracing::info!(blocks = held.len(), "LX Menu: overlay hook space released");
}

#[cfg(test)]
mod overlay_space_tests {
    use super::{HOOK_REACH, Region, free_near};

    const G: usize = 0x1_0000;
    const BASE: usize = 0x7000_0000_0000;
    const MODULE: (usize, usize) = (BASE, BASE + 0x40 * G);

    /// A map that is free but for `taken` (start, one past the end).
    fn map(taken: &[(usize, usize)]) -> impl Fn(usize) -> Option<Region> + '_ {
        move |at| {
            Some(match taken.iter().find(|&&(start, end)| start <= at && at < end) {
                Some(&(start, end)) => Region { free: false, allocation: start, end },
                None => {
                    let end = taken.iter().map(|t| t.0).filter(|&s| s > at).min().unwrap_or(usize::MAX);
                    Region { free: true, allocation: 0, end }
                }
            })
        }
    }

    #[test]
    fn the_nearest_below_the_module_are_taken_first() {
        let found = free_near(MODULE, G, 3, map(&[MODULE]));
        assert_eq!(found, [BASE - G, BASE - 2 * G, BASE - 3 * G]);
    }

    #[test]
    fn a_taken_stretch_is_stepped_over_and_the_rest_found_above() {
        let lowest = MODULE.1 - HOOK_REACH;
        let taken = [(lowest, BASE - G), MODULE, (MODULE.1, MODULE.1 + 4 * G)];
        let found = free_near(MODULE, G, 3, map(&taken));
        assert_eq!(found, [BASE - G, MODULE.1 + 4 * G, MODULE.1 + 5 * G]);
    }

    #[test]
    fn nothing_past_minhooks_reach_is_offered() {
        let taken = [(MODULE.1 - HOOK_REACH, BASE), MODULE, (MODULE.1, BASE + HOOK_REACH)];
        assert!(free_near(MODULE, G, 8, map(&taken)).is_empty());
    }
}

/// Starts the opted-in, offline story menu through its hosted plugin ABI.
#[cfg(windows)]
pub fn start_lx_story_menu(exe: &Path, image: &larp_loader::LoadedImage) {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };

    let Some(directory) = std::env::var_os("LX_MENU_DIR").filter(|value| !value.is_empty()) else {
        return;
    };
    if image.info().timestamp != 1_794_606_036 {
        tracing::warn!("LX Menu: this title build is outside the supported story profile");
        return;
    }
    let core = PathBuf::from(directory).join("shvi_core.dll");
    if !core.is_absolute() || !core.is_file() {
        tracing::warn!(path = %core.display(), "LX Menu: the hosted library is unavailable");
        return;
    }

    let wide: Vec<_> = core.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: the caller selected this local bundle. Its full UTF-16 path is
    // terminated; dependencies resolve only beside it or in the system folder.
    let module = unsafe {
        LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
    };
    if module.is_null() {
        tracing::warn!(error = %std::io::Error::last_os_error(), "LX Menu: library did not load");
        return;
    }

    #[repr(C)]
    struct TitleInfo {
        size: u32,
        version: u32,
        image_base: *mut c_void,
        image_size: u64,
        exe_path: *const u16,
    }

    // SAFETY: the module is loaded above. This export follows the hosted ABI
    // for the verified story menu bundle, version 1.
    let Some(entry) = (unsafe { GetProcAddress(module, c"victory_on_title_mapped".as_ptr().cast()) }) else {
        tracing::warn!("LX Menu: the hosted entry point is missing");
        return;
    };
    let start: unsafe extern "C" fn(*const TitleInfo) -> i32 = unsafe { std::mem::transmute(entry) };
    let title_path: Vec<_> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let title = TitleInfo {
        size: std::mem::size_of::<TitleInfo>() as u32,
        version: 1,
        image_base: image.base() as *mut c_void,
        image_size: u64::from(image.info().size_of_image),
        exe_path: title_path.as_ptr(),
    };
    // The call installs the overlay's hooks: the held blocks are theirs now.
    release_overlay_space();
    // SAFETY: the mapped image and the path stay alive for the call. The guest
    // has not begun executing, and the menu's own story-mode checks still apply.
    let status = unsafe { start(&title) };
    if status == 0 {
        tracing::info!("LX Menu: hosted initialization accepted");
    } else {
        tracing::warn!(status, "LX Menu: hosted initialization refused");
    }
}
