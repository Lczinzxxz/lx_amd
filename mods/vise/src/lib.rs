//! VISE (VI Script Extender) ported to PengVIn native Linux Mod ABI v1 (`libvise.so`).
//!
//! Runs VISE Core + Luau 0.748 runtime natively on top of `pengvin_mod::Host`, and accepts
//! child native `.so` mods (plugins, Luau script directories, and VFS overlays) via `vise-bridge`
//! over PengVIn's cross-mod event bus.

mod image_decode;
mod opus;
mod script_recovery;
mod script_sync;
mod texture_staging;
#[cfg(windows)]
mod win_compat;

use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use pengvin_mod::actions::{ActionId, KeyChord, PadChord};
use pengvin_mod::config::ConfigId;
use pengvin_mod::events::EVENT_EXCLUDE_SELF;
use pengvin_mod::input::{PAD_DPAD_LEFT, PAD_RIGHT_SHOULDER, Pad, VK_F4, VK_INSERT};
use pengvin_mod::overlay::Overlay;
use pengvin_mod::{Host, LogLevel, NativeMod, Utf8, declare_mod};
use script_sync::ScriptSync;
use texture_staging::TextureStage;
use vise_bridge::{
    TOPIC_READY, TOPIC_REGISTER_NATIVES, TOPIC_REGISTER_PLUGIN, TOPIC_REGISTER_SCRIPTS, TOPIC_REGISTER_VFS,
};

const TOPIC_GAMEUI_READY: &str = "vise.gameui.ready";
const TOPIC_GAMEUI_QUERY: &str = "vise.gameui.query";
const TOPIC_REGISTER_VK_PROVIDER: &str = "vise.input.register_vk_provider";
const TOPIC_EMIT_EVENT: &str = "vise:emit_event";
const TOPIC_RESCAN: &str = "vise:rescan";

unsafe extern "C" {
    fn pengvin_vise_init(host: *const pengvin_mod::HostApi, scripts_dir: *const std::ffi::c_char) -> bool;
    fn pengvin_vise_configure_devtools(enabled: bool, port_index: u32, allow_eval: bool, screenshot_backend: u32);
    fn pengvin_vise_register_plugin(
        name: *const std::ffi::c_char,
        init_ptr: usize,
        shutdown_ptr: usize,
    );
    fn pengvin_vise_register_shvi_plugin(
        name: *const std::ffi::c_char,
        dir: *const std::ffi::c_char,
        load_ptr: usize,
        unload_ptr: usize,
    );
    fn pengvin_vise_register_vicehook_plugin(
        name: *const std::ffi::c_char,
        dir: *const std::ffi::c_char,
        bind_ptr: usize,
        attach_ptr: usize,
        detach_ptr: usize,
        on_load_ptr: usize,
    );
    fn pengvin_vise_register_native_folder(name: *const std::ffi::c_char, dir: *const std::ffi::c_char, own: bool);
    fn pengvin_vise_register_vk_provider(fn_ptr: usize);
    fn pengvin_vise_toggle_menu();
    fn pengvin_vise_set_menu_toggle_action_id(id: ActionId);
    fn pengvin_vise_set_console_enabled(enabled: bool);
    fn pengvin_vise_menu_extension() -> *const std::ffi::c_void;
    fn pengvin_vise_vfs_anim_catalog() -> *const std::ffi::c_void;
    fn vise_vfs_register_override_root(dir: *const std::ffi::c_char) -> bool;
    fn vise_vfs_request_rescan();
    fn vise_textures_request_rescan() -> bool;
    fn pengvin_vise_emit_event(name: *const std::ffi::c_char, payload_json: *const std::ffi::c_char);
    fn pengvin_vise_get_gameui_api_v1() -> *const std::ffi::c_void;
    fn pengvin_vise_get_tick_counter() -> *const std::ffi::c_void;
    fn pengvin_vise_tick(frame: u32, dt: f64, player_ready: bool);
    fn pengvin_vise_overlay(surface: *const Overlay);
    fn pengvin_vise_on_key(vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool;
    fn pengvin_vise_on_mouse(buttons: u8, dx: i32, dy: i32, wheel: i32) -> bool;
    fn pengvin_vise_on_gamepad(slot: u32, connected: bool, pad: *mut Pad) -> u32;
    fn pengvin_vise_get_ui_bridge(out: *mut std::ffi::c_void, size: u32) -> i32;
    fn pengvin_vise_get_imgui_context() -> *mut std::ffi::c_void;
    fn pengvin_vise_get_imgui_alloc_funcs(
        out_alloc: *mut *mut std::ffi::c_void,
        out_free: *mut *mut std::ffi::c_void,
        out_user: *mut *mut std::ffi::c_void,
    );
    fn pengvin_vise_get_imgui_version() -> *const std::ffi::c_char;
    fn pengvin_vise_set_menu_open(open: i32);
    fn pengvin_vise_get_status(out_status: *mut std::ffi::c_void) -> i32;
    fn pengvin_vise_reload_plugin(name_or_path: *const std::ffi::c_char) -> i32;
    fn pengvin_vise_get_reloadable_plugin_count() -> u32;
    fn pengvin_vise_get_gameui_api(out_api: *mut std::ffi::c_void, api_size: u32) -> i32;
    fn pengvin_vise_get_story_script_api_v1(out_api: *mut std::ffi::c_void, api_size: u32) -> i32;
    fn pengvin_vise_get_modshop_api_v1(out_api: *mut std::ffi::c_void, api_size: u32) -> i32;
    fn pengvin_vise_get_vehicle_durability_api_v1(out_api: *mut std::ffi::c_void, api_size: u32) -> i32;
    fn pengvin_vise_get_timecycle_api_v1(out_api: *mut std::ffi::c_void, api_size: u32) -> i32;
    fn pengvin_vise_get_weapon_tuning_api_v1(out_api: *mut std::ffi::c_void, api_size: u32) -> i32;
    fn pengvin_vise_early_register_hook_v1(desc: *const std::ffi::c_void, out_id: *mut u32) -> i32;
    fn pengvin_vise_early_unregister_hook_v1(id: u32) -> i32;
    fn pengvin_vise_world_map_variant_v1(
        sprite: *const std::ffi::c_void,
        key: *mut u32,
        record: *mut *const std::ffi::c_void,
    ) -> i32;
    fn pengvin_vise_get_native_tracer_bridge(out: *mut std::ffi::c_void, size: u32) -> i32;
    fn pengvin_vise_set_input_capture(active: i32);
    fn pengvin_vise_shutdown();
    fn pengvin_vise_text_chain_original(site: usize) -> *mut std::ffi::c_void;
    fn pengvin_vise_text_chain_swap(
        site: usize,
        expected: *mut std::ffi::c_void,
        replacement: *mut std::ffi::c_void,
    ) -> bool;
}

// The "MCP port" choices, in the order of vise::port::kDevBridgePortPresets (port/dev_bridge_platform.hpp).
const DEVTOOLS_PORT_OPTIONS: [&str; 6] = ["19660 (default)", "19661", "19662", "19670", "19680", "20000"];
// The "Screenshot backend" choices, in the order of vise::port::DevBridgeScreenshotBackend.
const DEVTOOLS_SCREENSHOT_BACKEND_OPTIONS: [&str; 5] = ["Auto", "PengVIn card-grab", "X11", "Wayland", "Off"];

struct ViseMod {
    host: Host,
    scripts: ScriptSync,
    subs: Mutex<Vec<u64>>,
    warned_kept_textures: Mutex<HashSet<(PathBuf, PathBuf)>>,
    staged_stream_files: Mutex<Vec<PathBuf>>,
    staged_textures: Mutex<TextureStage>,
    #[cfg(windows)]
    win_shims: Mutex<Option<win_compat::PreloadedShims>>,
    mcp_enabled: AtomicBool,
    mcp_port_index: AtomicU32,
    mcp_allow_eval: AtomicBool,
    screenshot_backend: AtomicU32,
}

/// Hands the MCP settings to the DevBridge (port/dev_bridge_platform.cpp), which applies them on its thread.
fn push_devtools_config(m: &ViseMod) {
    unsafe {
        pengvin_vise_configure_devtools(
            m.mcp_enabled.load(Ordering::Acquire),
            m.mcp_port_index.load(Ordering::Acquire),
            m.mcp_allow_eval.load(Ordering::Acquire),
            m.screenshot_backend.load(Ordering::Acquire),
        );
    }
}

unsafe extern "C" fn on_mcp_enabled_change(user: usize, _id: ConfigId, value: bool) {
    if user == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let m = unsafe { &*(user as *const ViseMod) };
        m.mcp_enabled.store(value, Ordering::Release);
        push_devtools_config(m);
    }));
}

unsafe extern "C" fn on_mcp_port_change(user: usize, _id: ConfigId, index: u32) {
    if user == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let m = unsafe { &*(user as *const ViseMod) };
        m.mcp_port_index.store(index, Ordering::Release);
        push_devtools_config(m);
    }));
}

unsafe extern "C" fn on_mcp_allow_eval_change(user: usize, _id: ConfigId, value: bool) {
    if user == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let m = unsafe { &*(user as *const ViseMod) };
        m.mcp_allow_eval.store(value, Ordering::Release);
        push_devtools_config(m);
    }));
}

unsafe extern "C" fn on_screenshot_backend_change(user: usize, _id: ConfigId, index: u32) {
    if user == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let m = unsafe { &*(user as *const ViseMod) };
        m.screenshot_backend.store(index, Ordering::Release);
        push_devtools_config(m);
    }));
}

impl ViseMod {
    fn sync_scripts_dir(&self, src: &Path) {
        if self.scripts.add_dir(src) {
            self.host.log(
                LogLevel::Info,
                &format!("vise: staged Luau scripts from {}", src.display()),
            );
        }
    }

    fn register_vfs_dir(&self, src: &Path) {
        if !src.is_dir() {
            return;
        }
        // `ViseClient` emits immediately and re-emits on every `vise:ready`. Each subsystem below
        // deduplicates already-registered files/roots while still picking up any newly added files.
        let mut vfs_changed = false;
        let stream_src = src.join("stream");
        if stream_src.is_dir() {
            let dst_stream = vise_mods_root(&self.host).join("stream");
            let mut staged = self
                .staged_stream_files
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let before = staged.len();
            stage_stream_files(&stream_src, &stream_src, &dst_stream, &mut staged);
            if staged.len() > before {
                write_staged_manifest(&dst_stream, &staged);
                self.host.log(
                    LogLevel::Info,
                    &format!(
                        "vise: staged {} stream asset(s) from {} for vise-vfs",
                        staged.len() - before,
                        stream_src.display()
                    ),
                );
                vfs_changed = true;
            }
        }
        self.stage_textures(&src.join("textures"));

        // Layer 1 `<mount>/` overrides (e.g. `audio/sfx/*.awc`, `common/data/*.meta`) and `patches/`
        // belong to vise-vfs (`fiDevice`), not PengVIn's DirectStorage `register_vfs_override`
        // (which only matches host OS archive paths and disables DirectStorage block caching).
        if has_layer1_vfs_subdirs(src) {
            if fs::symlink_metadata(src).is_ok_and(|m| m.file_type().is_symlink()) {
                self.host.log(
                    LogLevel::Warn,
                    &format!(
                        "vise: skipped symlinked Layer 1 VFS root {} (vise-vfs requires a real directory)",
                        src.display()
                    ),
                );
            } else if let Ok(c_src) = CString::new(src.to_string_lossy().as_ref())
                && unsafe { vise_vfs_register_override_root(c_src.as_ptr()) }
            {
                self.host.log(
                    LogLevel::Info,
                    &format!("vise: registered Layer 1 VFS root {} for vise-vfs", src.display()),
                );
                vfs_changed = true;
            }
        }

        if vfs_changed {
            unsafe { vise_vfs_request_rescan() };
        }
    }

    /// Puts another mod's `mods/textures` in VISE's, and has vise-textures look there again if that added any.
    fn stage_textures(&self, src: &Path) {
        if !src.is_dir() {
            return;
        }
        // Held over the rescan, so that two mods registering at once are both in the last look.
        let mut stage = self.staged_textures.lock().unwrap_or_else(|e| e.into_inner());
        let outcome = stage.add_dir(src);
        let mut warned = self
            .warned_kept_textures
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let src_key = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
        for rel in &outcome.kept {
            if warned.insert((src_key.clone(), rel.clone())) {
                self.host.log(
                    LogLevel::Warn,
                    &format!(
                        "vise: kept the {} already in mods/textures instead of the one from {}",
                        rel.display(),
                        src.display()
                    ),
                );
            }
        }
        for (rel, why) in &outcome.failed {
            self.host.log(
                LogLevel::Warn,
                &format!("vise: could not stage {} from {}: {why}", rel.display(), src.display()),
            );
        }
        if outcome.added > 0 {
            self.host.log(
                LogLevel::Info,
                &format!(
                    "vise: staged {} texture file(s) from {} for vise-textures",
                    outcome.added,
                    src.display()
                ),
            );
            unsafe { vise_textures_request_rescan() };
        }
    }

    fn emit_gameui_ready(&self) {
        let api = unsafe { pengvin_vise_get_gameui_api_v1() } as usize;
        let ticks = unsafe { pengvin_vise_get_tick_counter() } as usize;
        if api != 0 {
            let payload = format!(r#"{{"api":"0x{api:x}","ticks":"0x{ticks:x}"}}"#);
            let _ = self.host.events().emit(TOPIC_GAMEUI_READY, &payload, EVENT_EXCLUDE_SELF);
        }
    }

    fn handle_event(&self, topic: &str, payload: &str) {
        if topic == TOPIC_GAMEUI_QUERY {
            self.emit_gameui_ready();
            return;
        }
        if topic == TOPIC_RESCAN {
            // A mod wrote `packages/<id>/` or loose files itself: scan them again, payload ignored.
            unsafe {
                vise_vfs_request_rescan();
                let _ = vise_textures_request_rescan();
            }
            self.host.log(LogLevel::Info, "VFS rescan requested by a mod");
            return;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(payload) else {
            return;
        };
        match topic {
            TOPIC_REGISTER_PLUGIN => {
                let Some(name) = val.get("name").and_then(|v| v.as_str()) else {
                    return;
                };
                let init_ptr = val
                    .get("init")
                    .and_then(|v| v.as_str())
                    .and_then(parse_hex_usize)
                    .unwrap_or(0);
                let shutdown_ptr = val
                    .get("shutdown")
                    .and_then(|v| v.as_str())
                    .and_then(parse_hex_usize)
                    .unwrap_or(0);
                let shvi_load_ptr = val
                    .get("shvi_load")
                    .and_then(|v| v.as_str())
                    .and_then(parse_hex_usize)
                    .unwrap_or(0);
                let shvi_unload_ptr = val
                    .get("shvi_unload")
                    .and_then(|v| v.as_str())
                    .and_then(parse_hex_usize)
                    .unwrap_or(0);
                let vicehook_ptr = |key: &str| {
                    val.get(key)
                        .and_then(|v| v.as_str())
                        .and_then(parse_hex_usize)
                        .unwrap_or(0)
                };
                let vh_bind = vicehook_ptr("vicehook_bind");
                let vh_attach = vicehook_ptr("vicehook_attach");
                if init_ptr != 0
                    && let Ok(cname) = CString::new(name)
                {
                    unsafe { pengvin_vise_register_plugin(cname.as_ptr(), init_ptr, shutdown_ptr) };
                } else if shvi_load_ptr != 0
                    && let Ok(cname) = CString::new(name)
                {
                    let dir_str = val.get("dir").and_then(|v| v.as_str()).unwrap_or("");
                    let cdir = CString::new(dir_str).unwrap_or_default();
                    unsafe {
                        pengvin_vise_register_shvi_plugin(
                            cname.as_ptr(),
                            cdir.as_ptr(),
                            shvi_load_ptr,
                            shvi_unload_ptr,
                        )
                    };
                } else if vh_bind != 0
                    && vh_attach != 0
                    && let Ok(cname) = CString::new(name)
                {
                    let dir_str = val.get("dir").and_then(|v| v.as_str()).unwrap_or("");
                    let cdir = CString::new(dir_str).unwrap_or_default();
                    unsafe {
                        pengvin_vise_register_vicehook_plugin(
                            cname.as_ptr(),
                            cdir.as_ptr(),
                            vh_bind,
                            vh_attach,
                            vicehook_ptr("vicehook_detach"),
                            vicehook_ptr("vicehook_on_load"),
                        )
                    };
                }
            }
            TOPIC_REGISTER_SCRIPTS => {
                if let Some(dir) = val.get("dir").and_then(|v| v.as_str()) {
                    self.sync_scripts_dir(Path::new(dir));
                }
            }
            TOPIC_REGISTER_NATIVES => {
                if let (Some(name), Some(dir)) =
                    (val.get("name").and_then(|v| v.as_str()), val.get("dir").and_then(|v| v.as_str()))
                    && let (Ok(cname), Ok(cdir)) = (CString::new(name), CString::new(dir))
                {
                    unsafe { pengvin_vise_register_native_folder(cname.as_ptr(), cdir.as_ptr(), false) };
                }
            }
            TOPIC_REGISTER_VFS => {
                if let Some(dir) = val.get("dir").and_then(|v| v.as_str()) {
                    self.register_vfs_dir(Path::new(dir));
                }
            }
            TOPIC_REGISTER_VK_PROVIDER => {
                if let Some(fn_ptr) = val
                    .get("fn")
                    .and_then(|v| v.as_str())
                    .and_then(parse_hex_usize)
                    && fn_ptr != 0
                {
                    unsafe { pengvin_vise_register_vk_provider(fn_ptr) };
                }
            }
            TOPIC_EMIT_EVENT => {
                let Some(name) = val.get("name").and_then(|v| v.as_str()) else {
                    return;
                };
                let payload_str = match val.get("payload") {
                    None | Some(serde_json::Value::Null) => String::new(),
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                };
                if let (Ok(cname), Ok(cpayload)) = (CString::new(name), CString::new(payload_str)) {
                    unsafe { pengvin_vise_emit_event(cname.as_ptr(), cpayload.as_ptr()) };
                }
            }
            _ => {}
        }
    }
}

fn parse_hex_usize(s: &str) -> Option<usize> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        usize::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<usize>().ok()
    }
}

/// True when `src` contains at least one non-symlink subfolder that vise-vfs Layer 1 or XML
/// patches inspect (anything other than `stream`, `textures`, `.vise_cache`, or `.disabled`).
fn has_layer1_vfs_subdirs(src: &Path) -> bool {
    let Ok(entries) = fs::read_dir(src) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let reserved = name.to_str().is_some_and(|s| {
            s.eq_ignore_ascii_case("stream")
                || s.eq_ignore_ascii_case("textures")
                || s.eq_ignore_ascii_case(".vise_cache")
                || s.eq_ignore_ascii_case(".disabled")
        });
        if !reserved {
            return true;
        }
    }
    false
}

const STAGED_MANIFEST: &str = ".pengvin-staged";

fn cleanup_staged_manifest(dst_stream: &Path) {
    let manifest = dst_stream.join(STAGED_MANIFEST);
    let Ok(text) = fs::read_to_string(&manifest) else {
        return;
    };
    for line in text.lines() {
        let rel = line.trim();
        if rel.is_empty() || rel.contains("..") || Path::new(rel).is_absolute() {
            continue;
        }
        let target = dst_stream.join(rel);
        let _ = fs::remove_file(&target);
    }
    let _ = fs::remove_file(&manifest);
}

fn write_staged_manifest(dst_stream: &Path, files: &[PathBuf]) {
    let _ = fs::create_dir_all(dst_stream);
    let mut body = String::new();
    for path in files {
        if let Ok(rel) = path.strip_prefix(dst_stream) {
            body.push_str(&rel.to_string_lossy());
            body.push('\n');
        }
    }
    let _ = fs::write(dst_stream.join(STAGED_MANIFEST), body);
}

fn stage_stream_files(root: &Path, cur: &Path, dst_root: &Path, staged: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(cur) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            stage_stream_files(root, &path, dst_root, staged);
        } else if meta.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let target = dst_root.join(rel);
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
            // Replace stale symlinks; never overwrite a user's own regular file.
            if let Ok(tmeta) = fs::symlink_metadata(&target) {
                if tmeta.file_type().is_symlink() {
                    let _ = fs::remove_file(&target);
                } else {
                    continue;
                }
            }
            // vise-vfs skips symlinks, so use a hard link (falling back to a copy across devices).
            if fs::hard_link(&path, &target).is_ok() || fs::copy(&path, &target).is_ok() {
                staged.push(target);
            }
        }
    }
}

unsafe extern "C" fn on_bridge_event(user: usize, name: Utf8, payload: Utf8) {
    if user == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let this = unsafe { &*(user as *const ViseMod) };
        let topic = unsafe { name.text(256) }.unwrap_or("");
        let body = unsafe { payload.text(32768) }.unwrap_or("");
        this.handle_event(topic, body);
    }));
}

unsafe extern "C" fn on_toggle_menu(_user: usize, _id: ActionId) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        unsafe { pengvin_vise_toggle_menu() };
    }));
}

/// Host config callback (script tick thread) for the "Native console" setting.
unsafe extern "C" fn on_console_setting(_user: usize, _id: ConfigId, value: bool) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        unsafe { pengvin_vise_set_console_enabled(value) };
    }));
}

impl NativeMod for ViseMod {
    const HAS_OVERLAY: bool = true;
    const HAS_KEY_LISTENER: bool = true;
    const HAS_MOUSE_LISTENER: bool = true;
    const HAS_GAMEPAD_LISTENER: bool = true;

    fn init(host: Host) -> Result<Self, String> {
        let data_dir = Path::new(host.data_dir());
        let scripts_stage = data_dir.join("scripts");
        // The player's own, in the data folder: an update of VISE replaces its mod folder whole.
        // On Windows that is the mods folder itself, the one place for everything.
        let mods_dir = Path::new(host.mod_dir()).parent().unwrap_or(Path::new(""));
        let own_scripts = if cfg!(windows) { mods_dir.join("scripts") } else { data_dir.join("user-scripts") };
        // Before the staging dir is emptied: it may have the last copy of scripts an update deleted.
        let recovered = script_recovery::recover(&scripts_stage, &own_scripts, data_dir, mods_dir);
        match &recovered {
            Ok(files) if files.is_empty() => {}
            Ok(files) => {
                let names: Vec<_> = files.iter().map(|rel| rel.display().to_string()).collect();
                host.log(
                    LogLevel::Warn,
                    &format!(
                        "vise: saved {} script file(s) no mod has any more in {}; move your own to {} to use them: {}",
                        files.len(),
                        data_dir.join(script_recovery::RECOVERED).display(),
                        own_scripts.display(),
                        names.join(", ")
                    ),
                );
            }
            Err(err) => host.log(
                LogLevel::Warn,
                &format!("vise: {} is not emptied, as scripts in it could not be saved: {err}", scripts_stage.display()),
            ),
        }
        // Fresh staging dir so disabled mods' old scripts never linger across launches,
        // while preserving `.data/` where Luau `vise.storage` persists mod save state.
        if recovered.is_ok()
            && scripts_stage.is_dir()
            && let Ok(entries) = fs::read_dir(&scripts_stage)
        {
            for entry in entries.flatten() {
                if entry.file_name() == ".data" {
                    continue;
                }
                let p = entry.path();
                if p.is_dir() {
                    let _ = fs::remove_dir_all(&p);
                } else {
                    let _ = fs::remove_file(&p);
                }
            }
        }
        fs::create_dir_all(&scripts_stage)
            .map_err(|e| format!("failed creating VISE scripts dir: {e}"))?;

        let scripts = ScriptSync::new(
            scripts_stage.clone(),
            Box::new(move |problem, text| {
                let level = if problem { LogLevel::Warn } else { LogLevel::Info };
                host.log(level, &format!("vise: {text}"));
            }),
        );
        scripts.add_dir(&PathBuf::from(host.mod_dir()).join("scripts"));
        #[cfg(windows)]
        scripts.set_mods_folder(mods_dir);
        #[cfg(not(windows))]
        match scripts.set_own_dir(&own_scripts) {
            Ok(()) => host.log(LogLevel::Info, &format!("vise: your own Luau scripts go in {}", own_scripts.display())),
            Err(err) => host.log(LogLevel::Warn, &format!("vise: no scripts from {}: {err}", own_scripts.display())),
        }

        // Plugins put where ReVISE and other loaders keep the player's own: loaded as they are, after those of installed mods.
        let own_plugins = data_dir.join("user-plugins");
        if own_plugins.is_dir()
            && let Ok(dir) = CString::new(own_plugins.to_string_lossy().as_ref())
        {
            unsafe { pengvin_vise_register_native_folder(c"user-plugins".as_ptr(), dir.as_ptr(), true) };
        }

        // Clean up any stream assets staged in a previous session before vise-vfs runs its initial scan.
        let mods_root = vise_mods_root(&host);
        cleanup_staged_manifest(&mods_root.join("stream"));

        // The same for textures, before vise-textures looks.
        let staged_textures = TextureStage::new(mods_root.join("textures"));
        staged_textures.clear_leftovers();

        #[cfg(windows)]
        let win_shims = match win_compat::prepare_and_preload(data_dir, env!("VISE_MOD_VERSION")) {
            Ok(shims) => {
                host.log(
                    LogLevel::Info,
                    &format!("vise: Windows plugin root ready at {}", data_dir.display()),
                );
                Some(shims)
            }
            Err(err) => {
                host.log(
                    LogLevel::Warn,
                    &format!("vise: Windows plugin compat shims unavailable: {err}"),
                );
                None
            }
        };

        let c_scripts = CString::new(scripts_stage.to_string_lossy().as_ref())
            .map_err(|e| format!("invalid scripts path: {e}"))?;
        let ok = unsafe { pengvin_vise_init(host.raw(), c_scripts.as_ptr()) };
        if !ok {
            return Err("pengvin_vise_init failed".to_owned());
        }
        if let Err(err) = scripts.start() {
            host.log(LogLevel::Warn, &format!("vise: edited scripts will not reload: {err}"));
        }

        Ok(Self {
            host,
            scripts,
            subs: Mutex::new(Vec::new()),
            warned_kept_textures: Mutex::new(HashSet::new()),
            staged_stream_files: Mutex::new(Vec::new()),
            staged_textures: Mutex::new(staged_textures),
            #[cfg(windows)]
            win_shims: Mutex::new(win_shims),
            mcp_enabled: AtomicBool::new(false),
            mcp_port_index: AtomicU32::new(0),
            mcp_allow_eval: AtomicBool::new(false),
            screenshot_backend: AtomicU32::new(0),
        })
    }

    fn register(&self, host: Host) -> Result<(), String> {
        let user = std::ptr::from_ref(self) as usize;
        // DevBridge / MCP (tools/vise-mcp): off unless turned on here or in vise.ini [dev_bridge].
        let cfg = host.config();
        let enabled_id = cfg
            .register_bool(
                "mcp_enabled",
                "Enable MCP bridge",
                "Starts the loopback VISE DevBridge HTTP server for AI/MCP tooling.",
                false,
                Some(on_mcp_enabled_change),
                user,
            )
            .ok_or_else(|| "failed to register 'mcp_enabled' setting".to_owned())?;
        self.mcp_enabled.store(cfg.get_bool(enabled_id), Ordering::Release);

        let port_id = cfg
            .register_choice(
                "mcp_port",
                "MCP port",
                "Loopback port for the DevBridge; falls back to other presets/sequential ports if busy.",
                &DEVTOOLS_PORT_OPTIONS,
                0,
                Some(on_mcp_port_change),
                user,
            )
            .ok_or_else(|| "failed to register 'mcp_port' setting".to_owned())?;
        self.mcp_port_index.store(cfg.get_choice(port_id), Ordering::Release);

        let eval_id = cfg
            .register_bool(
                "mcp_allow_eval",
                "Allow Luau eval",
                "Allows arbitrary Luau snippets through the MCP vise_eval tool and /v1/eval endpoint.",
                false,
                Some(on_mcp_allow_eval_change),
                user,
            )
            .ok_or_else(|| "failed to register 'mcp_allow_eval' setting".to_owned())?;
        self.mcp_allow_eval.store(cfg.get_bool(eval_id), Ordering::Release);

        let backend_id = cfg
            .register_choice(
                "mcp_screenshot_backend",
                "Screenshot backend",
                "Capture backend for MCP screenshots: Auto prefers PengVIn card-grab for clean frames and Wayland/X11 for composited frames.",
                &DEVTOOLS_SCREENSHOT_BACKEND_OPTIONS,
                0,
                Some(on_screenshot_backend_change),
                user,
            )
            .ok_or_else(|| "failed to register 'mcp_screenshot_backend' setting".to_owned())?;
        self.screenshot_backend.store(cfg.get_choice(backend_id), Ordering::Release);
        push_devtools_config(self);

        if let Some(toggle_id) = host
            .actions()
            .action("toggle_overlay", "Toggle VISE Menu")
            .description("Opens or closes VISE Menu.")
            .default_key(KeyChord::key(VK_INSERT))
            .default_pad(PadChord::new(PAD_RIGHT_SHOULDER | PAD_DPAD_LEFT))
            .consume(true)
            .on_trigger(on_toggle_menu, user)
        {
            unsafe { pengvin_vise_set_menu_toggle_action_id(toggle_id) };
        }
        // As upstream (menu_settings.hpp, menu_toggle_keys): F4 opens the menu too, for keyboards
        // without Insert. An action has one default key, so this is its own, with its own rebind.
        let _ = host
            .actions()
            .action("toggle_overlay_alt", "Toggle VISE Menu (second key)")
            .description("Also opens or closes the VISE menu.")
            .default_key(KeyChord::key(VK_F4))
            .consume(true)
            .on_trigger(on_toggle_menu, user);

        // Upstream ships vise-console in plugins/.disabled: off until the player turns it on.
        let cfg = host.config();
        match cfg.register_bool(
            "native_console",
            "Native console (`)",
            "VISE's developer console for calling natives by name. When on, the ` key opens and \
             closes it. Settings: plugins/vise-console.ini in the mod folder.",
            false,
            Some(on_console_setting),
            user,
        ) {
            Some(id) => unsafe { pengvin_vise_set_console_enabled(cfg.get_bool(id)) },
            None => host.log(
                LogLevel::Warn,
                "vise: the Native console setting could not be registered; the console stays off",
            ),
        }

        let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        for topic in [
            TOPIC_REGISTER_PLUGIN,
            TOPIC_REGISTER_SCRIPTS,
            TOPIC_REGISTER_NATIVES,
            TOPIC_REGISTER_VFS,
            TOPIC_GAMEUI_QUERY,
            TOPIC_REGISTER_VK_PROVIDER,
            TOPIC_EMIT_EVENT,
            TOPIC_RESCAN,
        ] {
            if let Some(h) = host.events().subscribe(topic, on_bridge_event, user) {
                subs.push(h);
            }
        }
        drop(subs);
        let _ = host.events().emit(TOPIC_READY, "{}", EVENT_EXCLUDE_SELF);
        self.emit_gameui_ready();
        Ok(())
    }

    fn tick(&self, frame: u32, dt: f64, player_ready: bool) {
        unsafe { pengvin_vise_tick(frame, dt, player_ready) };
    }

    fn overlay(&self, surface: &Overlay) {
        unsafe { pengvin_vise_overlay(surface as *const Overlay) };
    }

    fn on_key(&self, vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool {
        unsafe { pengvin_vise_on_key(vk, down, repeats, modifiers) }
    }

    fn on_mouse(&self, buttons: u8, dx: i32, dy: i32, wheel: i32) -> bool {
        unsafe { pengvin_vise_on_mouse(buttons, dx, dy, wheel) }
    }

    // The QoL worker's pad A press for auto_skip_intro (port/qol_platform.cpp).
    fn on_gamepad(&self, slot: u32, connected: bool, pad: &mut Pad) -> u32 {
        unsafe { pengvin_vise_on_gamepad(slot, connected, pad as *mut Pad) }
    }

    fn shutdown(&self) {
        self.scripts.stop();
        let subs = std::mem::take(&mut *self.subs.lock().unwrap_or_else(|e| e.into_inner()));
        for h in subs {
            let _ = self.host.events().unsubscribe(h);
        }
        let files = std::mem::take(
            &mut *self
                .staged_stream_files
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        for file in files {
            let _ = fs::remove_file(&file);
        }
        let _ = fs::remove_file(
            vise_mods_root(&self.host)
                .join("stream")
                .join(STAGED_MANIFEST),
        );
        // vise-textures holds what it read in memory.
        self.staged_textures.lock().unwrap_or_else(|e| e.into_inner()).clear();
        unsafe { pengvin_vise_shutdown() };
        #[cfg(windows)]
        {
            let _ = self.win_shims.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }
}

fn vise_mods_root(host: &Host) -> PathBuf {
    #[cfg(windows)]
    {
        // The one place for everything: `textures` and `stream` lie in the mods folder.
        if let Some(mods) = Path::new(host.mod_dir()).parent().filter(|mods| !mods.as_os_str().is_empty()) {
            return mods.to_path_buf();
        }
    }
    PathBuf::from(host.mod_dir()).join("mods")
}

#[cfg(not(test))]
declare_mod!(ViseMod);

#[cfg(test)]
mod tests;

#[cfg(not(test))]
mod cdylib_exports {
    use super::*;

    // Exported for child plugins that must hook the title's text lookup, which VISE detours already (PengVIn gives each
    // function to one mod). See pengvin_vise_text_chain_original in port/pengvin_vise.cpp. A plugin finds these with
    // dlsym on the loaded libvise.so (or via vise_core.dll on Windows).

    /// The function VISE calls for text lookups it does not answer, or null if `site` is not the text lookup, VISE's
    /// text hook is not installed, or another plugin is already in the chain.
    #[unsafe(no_mangle)]
    pub extern "C" fn vise_text_chain_original(site: usize) -> *mut std::ffi::c_void {
        unsafe { pengvin_vise_text_chain_original(site) }
    }

/// `vise_core_get_ui_bridge` of VISE's `core_runtime.h`: the drawing functions for a native plugin's settings tab.
///
/// # Safety
/// `out_bridge` must be null or point at `bridge_size` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_get_ui_bridge(out_bridge: *mut std::ffi::c_void, bridge_size: u32) -> i32 {
    unsafe { pengvin_vise_get_ui_bridge(out_bridge, bridge_size) }
}

/// `vise_core_set_menu_open` of VISE's `core_runtime.h`: says whether a plugin's own menu is open.
#[unsafe(no_mangle)]
pub extern "C" fn vise_core_set_menu_open(open: i32) {
    unsafe { pengvin_vise_set_menu_open(open) }
}

/// `vise_core_get_status` of VISE's `core_runtime.h`: lock-free runtime status snapshot.
///
/// # Safety
/// `out_status` must be null or point at a writable `vise_core_status_info_t` with `size >= 24`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_get_status(out_status: *mut std::ffi::c_void) -> i32 {
    unsafe { pengvin_vise_get_status(out_status) }
}

/// `vise_core_get_gameui_api` of VISE's `core_runtime.h`: copies `vise_gameui_api_v1` up to `api_size`.
///
/// # Safety
/// `out_api` must be null or point at `api_size` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_get_gameui_api(out_api: *mut std::ffi::c_void, api_size: u32) -> i32 {
    unsafe { pengvin_vise_get_gameui_api(out_api, api_size) }
}

/// `vise_core_get_story_script_api_v1` of VISE's `vise_story_script.h`: copies `vise_story_script_api_v1`.
///
/// # Safety
/// `out_api` must be null or point at `api_size` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_get_story_script_api_v1(out_api: *mut std::ffi::c_void, api_size: u32) -> i32 {
    unsafe { pengvin_vise_get_story_script_api_v1(out_api, api_size) }
}

/// `vise_core_get_modshop_api_v1` of VISE's `modshop_tables.hpp`: copies `vise_modshop_api_v1`.
///
/// # Safety
/// `out_api` must be null or point at `api_size` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_get_modshop_api_v1(out_api: *mut std::ffi::c_void, api_size: u32) -> i32 {
    unsafe { pengvin_vise_get_modshop_api_v1(out_api, api_size) }
}

/// `vise_core_get_vehicle_durability_api_v1` of VISE's `vehicle_durability.hpp`: copies `vise_vehicle_durability_api_v1`.
///
/// # Safety
/// `out_api` must be null or point at `api_size` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_get_vehicle_durability_api_v1(
    out_api: *mut std::ffi::c_void,
    api_size: u32,
) -> i32 {
    unsafe { pengvin_vise_get_vehicle_durability_api_v1(out_api, api_size) }
}

/// `vise_core_get_timecycle_api_v1` of VISE's `timecycle.hpp`: copies `vise_timecycle_api_v1`.
///
/// # Safety
/// `out_api` must be null or point at `api_size` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_get_timecycle_api_v1(out_api: *mut std::ffi::c_void, api_size: u32) -> i32 {
    unsafe { pengvin_vise_get_timecycle_api_v1(out_api, api_size) }
}

/// `vise_core_get_weapon_tuning_api_v1` of VISE's `weapon_tuning.hpp`: copies `vise_weapon_tuning_api_v1`.
///
/// # Safety
/// `out_api` must be null or point at `api_size` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_get_weapon_tuning_api_v1(out_api: *mut std::ffi::c_void, api_size: u32) -> i32 {
    unsafe { pengvin_vise_get_weapon_tuning_api_v1(out_api, api_size) }
}

/// `vise_core_early_register_hook_v1` of VISE's `core_dll.cpp`: registers an early entry hook.
///
/// # Safety
/// `desc` must be null or point at a valid `vise_early_hook_desc_v1`; `out_id` must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_early_register_hook_v1(
    desc: *const std::ffi::c_void,
    out_id: *mut u32,
) -> i32 {
    unsafe { pengvin_vise_early_register_hook_v1(desc, out_id) }
}

/// `vise_core_early_unregister_hook_v1` of VISE's `core_dll.cpp`: removes a previously registered early hook.
#[unsafe(no_mangle)]
pub extern "C" fn vise_core_early_unregister_hook_v1(id: u32) -> i32 {
    unsafe { pengvin_vise_early_unregister_hook_v1(id) }
}

/// `vise_world_map_variant_v1` of VISE's `core_runtime.h`: per-marker native map sprite variant lookup.
///
/// # Safety
/// `sprite` must be null or point at a valid `vise_gameui_map_sprite_v1`; `key` and `record` must be
/// null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_world_map_variant_v1(
    sprite: *const std::ffi::c_void,
    key: *mut u32,
    record: *mut *const std::ffi::c_void,
) -> i32 {
    unsafe { pengvin_vise_world_map_variant_v1(sprite, key, record) }
}

/// `vise_core_get_native_tracer_bridge` of VISE's `native_tracer.hpp`: copies `vise_native_tracer_api_v1`.
///
/// # Safety
/// `out` must be null or point at `size` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_get_native_tracer_bridge(out: *mut std::ffi::c_void, size: u32) -> i32 {
    unsafe { pengvin_vise_get_native_tracer_bridge(out, size) }
}

/// `vise_core_reload_plugin` of VISE's `core_runtime.h`: queues a reload of a native plugin from the mod's
/// plugins folder (a UTF-8 filename, stem or path; null reloads every eligible one). Returns whether the request
/// was queued; results go to the log. Plugins other PengVIn mods hand over are restart-scoped.
///
/// # Safety
/// `name_or_path` must be null or point at a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_core_reload_plugin(name_or_path: *const std::ffi::c_char) -> i32 {
    unsafe { pengvin_vise_reload_plugin(name_or_path) }
}

/// `vise_core_get_reloadable_plugin_count` of VISE's `core_runtime.h`: native plugins a reload can restart.
#[unsafe(no_mangle)]
pub extern "C" fn vise_core_get_reloadable_plugin_count() -> u32 {
    unsafe { pengvin_vise_get_reloadable_plugin_count() }
}

// Not exported on PengVIn:
// - `vise_core_notify_phase2_v1`: the startup-VFS phase-2 entry of a startup adapter; PengVIn has no such
//   lifecycle call for mods.
// - built-in vise-vfs's `vise_vfs_query_startup_v1`: only a startup adapter calls it, and Windows VISE's
//   shipped host has none either.

/// `vise_core_set_input_capture` of VISE's `core_dll.cpp`: while on, the navigation and typing keys of an open
/// plugin menu are kept from the game. Dropped when a native plugin faults after it was taken, and at shutdown.
#[unsafe(no_mangle)]
pub extern "C" fn vise_core_set_input_capture(active: i32) {
    unsafe { pengvin_vise_set_input_capture(active) }
}

/// Replaces that function with `replacement` if it is still `expected`; false otherwise.
#[unsafe(no_mangle)]
pub extern "C" fn vise_text_chain_swap(
    site: usize,
    expected: *mut std::ffi::c_void,
    replacement: *mut std::ffi::c_void,
) -> bool {
    unsafe { pengvin_vise_text_chain_swap(site, expected, replacement) }
}


/// VISE Menu extension ABI for native plugins loaded by PengVIn.
#[unsafe(no_mangle)]
pub extern "C" fn vise_menu_get_ext_v1() -> *const std::ffi::c_void {
    unsafe { pengvin_vise_menu_extension() }
}

/// Built-in vise-vfs's custom-animation catalog (`vise_vfs_anim.h`), as vise-vfs.asi exports it on Windows.
/// vise-luau (`vise.anim.list_custom`, `vise.anim.graph.*`) and VISE Menu read it through this symbol.
#[unsafe(no_mangle)]
pub extern "C" fn vise_vfs_get_anim_catalog_v1() -> *const std::ffi::c_void {
    unsafe { pengvin_vise_vfs_anim_catalog() }
}

/// Shared Dear ImGui context for native plugins' `register_ui` callbacks (see `vise/port/vise_imgui_port.h`).
/// Returns null outside an active `register_ui` frame or off the overlay thread.
#[unsafe(no_mangle)]
pub extern "C" fn vise_core_get_imgui_context() -> *mut std::ffi::c_void {
    unsafe { pengvin_vise_get_imgui_context() }
}

/// Dear ImGui allocator functions paired with [`vise_core_get_imgui_context`].
#[unsafe(no_mangle)]
pub extern "C" fn vise_core_get_imgui_alloc_funcs(
    out_alloc: *mut *mut std::ffi::c_void,
    out_free: *mut *mut std::ffi::c_void,
    out_user: *mut *mut std::ffi::c_void,
) {
    unsafe { pengvin_vise_get_imgui_alloc_funcs(out_alloc, out_free, out_user) }
}

/// Dear ImGui version string compiled into `libvise.so` (`IMGUI_VERSION`, e.g. `"1.91.6"`).
#[unsafe(no_mangle)]
pub extern "C" fn vise_core_get_imgui_version() -> *const std::ffi::c_char {
    unsafe { pengvin_vise_get_imgui_version() }
}
}
