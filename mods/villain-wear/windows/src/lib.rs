//! Villain Wear: the Create-A-Character wardrobe tool, standalone DLL foundation. Loads into the game's process (from Darner's
//! `mods` folder, or any loader that calls `LoadLibrary`), finds the game's image, installs one
//! chained every-frame hook, and runs queued wardrobe jobs on the game's frame thread behind a fault
//! guard. At this milestone nothing changes the character: the game adapter (`live`) answers
//! `Unsupported`, so the hook, queue, engine and guard can be proven before any gameplay call exists.
//!
//! What it logs (`villain-wear.log` beside the DLL): load, game found, catalog and slot files read, guard
//! self-test result, frame hook placed (and whether chained), the first frame's thread and TLS state,
//! and the frame rate over the first 600 frames.
//!
//! Files read from beside the DLL: `catalog-kerosene.tsv`, `catalog-menyoo.tsv` (made by tools/gen_catalog*.py;
//! either may be missing), `catalog-basemesh.tsv` (base-item grouping hints, tools/gen_basemesh.py; optional) and
//! `cac-outfits.txt` (named looks), `villain-wear-styles.tsv` (wear styles and hat hair, findings/CS-wear-styles.md;
//! optional).

#![allow(dead_code, non_snake_case, static_mut_refs, unsafe_op_in_unsafe_fn, clippy::missing_safety_doc)]

mod exports;
#[path = "../../src/ident.rs"]
mod ident;
#[path = "../../src/install_state.rs"]
mod install_state;
mod iat;
mod input;
mod render;
#[path = "../../src/frame.rs"]
mod frame;
#[path = "../../src/perf_log.rs"]
mod perf_log;
mod guard;
#[allow(dead_code)]
mod hook;
#[path = "../../src/live.rs"]
mod live;
#[path = "../../src/controls.rs"]
mod controls;
#[path = "../../src/overlay.rs"]
mod overlay;
#[path = "../../src/probe_live.rs"]
mod probe_live;
#[allow(dead_code)]
#[path = "../../src/probe_logic/mod.rs"]
mod probe_logic;
#[path = "../../src/parlor_logic.rs"]
mod parlor_logic;
#[path = "../../src/parlor.rs"]
mod parlor;
#[path = "../../src/gate_feed.rs"]
mod gate_feed;
#[cfg(feature = "testkit")]
#[path = "../../src/live_world.rs"]
mod live_world;
#[cfg(feature = "testkit")]
#[path = "../../src/studio_link.rs"]
mod studio_link;
#[path = "../../src/wears.rs"]
mod wears;
#[path = "../../src/pswap/mod.rs"]
mod pswap;
#[path = "../../src/wears_logic.rs"]
mod wears_logic;
#[path = "../../src/config_audit_logic.rs"]
mod config_audit_logic;
#[path = "../../src/garment_studio_logic.rs"]
mod garment_studio_logic;
#[allow(dead_code)]
mod mem;
#[path = "../../src/preview_copy.rs"]
mod preview_copy;
#[path = "../../src/anim_play.rs"]
mod anim_play;
#[path = "../../src/anim_wheel.rs"]
mod anim_wheel;
#[path = "../../src/coll_dress.rs"]
mod coll_dress;
#[path = "../../src/body_split.rs"]
mod body_split;
#[path = "../../src/body_split_logic.rs"]
mod body_split_logic;
#[path = "../../src/outfits.rs"]
mod outfits;
#[path = "../../src/outfits_logic.rs"]
mod outfits_logic;
#[path = "../../src/player_wear.rs"]
mod player_wear;
#[path = "../../src/player_wear_logic.rs"]
mod player_wear_logic;
#[path = "../../src/model_swap.rs"]
mod model_swap;
#[path = "../../src/lead_inventory.rs"]
mod lead_inventory;
#[path = "../../src/tattoo_stack.rs"]
mod tattoo_stack;
#[path = "../../src/kept_look_logic.rs"]
mod kept_look_logic;
#[path = "../../src/target.rs"]
mod target;
#[path = "../../src/target_logic.rs"]
mod target_logic;
#[path = "../../src/kero_npc.rs"]
mod kero_npc;
#[path = "../../src/kero_npc_logic.rs"]
mod kero_npc_logic;
#[path = "../../src/section_cam.rs"]
mod section_cam;
#[path = "../../src/skin_tone.rs"]
mod skin_tone;
#[path = "../../src/title_pause.rs"]
mod title_pause;
#[path = "../../src/item_alias.rs"]
mod item_alias;
#[allow(dead_code)]
#[path = "../../src/item_alias_sites.rs"]
mod item_alias_sites;
#[path = "../../src/item_tables.rs"]
mod item_tables;
#[allow(dead_code)]
#[path = "../../src/item_tables_logic.rs"]
mod item_tables_logic;
#[allow(dead_code)]
#[path = "../../src/skin_tone_logic.rs"]
mod skin_tone_logic;
#[path = "../../src/skin_match_logic.rs"]
mod skin_match_logic;
#[path = "../../src/walk_style.rs"]
mod walk_style;
#[path = "../../src/body_presets.rs"]
mod body_presets;
#[path = "../../src/body_shape.rs"]
mod body_shape;
#[path = "../../src/size_guard.rs"]
mod size_guard;
#[path = "../../src/hair_hit.rs"]
mod hair_hit;
#[path = "../../src/hair_hit_logic.rs"]
mod hair_hit_logic;
#[path = "../../src/fitness.rs"]
mod fitness;
#[path = "../../src/story_body.rs"]
mod story_body;
#[path = "../../src/story_body_logic.rs"]
mod story_body_logic;
#[path = "../../src/face_sculpt.rs"]
mod face_sculpt;
#[path = "../../src/face_mesh.rs"]
mod face_mesh;
#[path = "../../src/hair_colour.rs"]
mod hair_colour;
#[path = "../../src/strand_zones_logic.rs"]
mod strand_zones_logic;
#[allow(dead_code)]
#[path = "../../src/hair_map_logic.rs"]
mod hair_map_logic;
#[path = "../../src/noon.rs"]
mod noon;
#[path = "../../src/world_freeze.rs"]
mod world_freeze;
#[path = "../../src/world_freeze_logic.rs"]
mod world_freeze_logic;
#[path = "../../src/dnd.rs"]
mod dnd;
#[path = "../../src/dnd_logic.rs"]
mod dnd_logic;
#[path = "../../src/nails_cam_logic.rs"]
mod nails_cam_logic;
#[path = "../../src/appearance.rs"]
mod appearance;
#[path = "../../src/appearance_logic.rs"]
mod appearance_logic;
#[path = "../../src/capture.rs"]
mod capture;
#[path = "../../src/appearance_ops.rs"]
mod appearance_ops;
#[path = "../../src/appearance_ops_logic.rs"]
mod appearance_ops_logic;
#[path = "../../src/undress.rs"]
mod undress;
#[path = "../../src/undress_logic.rs"]
mod undress_logic;
#[path = "../../src/voice_mod.rs"]
mod voice_mod;
#[path = "../../src/dress_gate.rs"]
mod dress_gate;
#[path = "../../src/dress_gate_logic.rs"]
mod dress_gate_logic;
#[path = "../../src/tail_hook_logic.rs"]
mod tail_hook_logic;
#[path = "../../src/unwearable.rs"]
mod unwearable;
#[path = "../../src/view_code.rs"]
mod view_code;
#[path = "../../src/handler_check.rs"]
mod handler_check;
mod platform;
#[path = "../../src/data_files.rs"]
mod data_files;
#[cfg(feature = "testkit")]
pub(crate) use data_files::add_heights;
pub(crate) use data_files::{
    append_beside, catalog, catalog_category, cfg_text, has_hat_hair, headwear_hair_var, log, no_default_var,
    protag_swap_body_theirs, protag_swap_dress, read_beside, read_data_or_builtin, write_beside_atomic, CATALOG,
    PEOPLE_PIECES, PROTAG_SWAP_LOADED, STORY_CAST,
};
use data_files::load_catalog;
#[cfg(feature = "testkit")]
#[path = "../../src/testkit/mod.rs"]
mod testkit;
#[cfg(feature = "testkit")]
pub(crate) use testkit::{
    card_capture, card_capture_logic, card_player, card_player_logic, fur_capture, fur_probe, fur_probe_logic,
    native_trace, native_trace_logic, owner_input_logic, photo_spot, photo_spot_logic, probe, recolor_logic,
    recolor_test, shop_cam_log, shop_cam_logic, test_suite, test_suite_logic, tint_test,
};
mod hotkeys;
#[path = "../../src/cam_frame.rs"]
mod cam_frame;
#[path = "../../src/focus_session.rs"]
mod focus_session;
#[path = "../../src/script_host.rs"]
mod script_host;
#[path = "../../src/startup.rs"]
mod startup;
mod vise_link;
#[path = "../../src/dropped.rs"]
mod dropped;
#[path = "../../src/fur_copies.rs"]
mod fur_copies;
#[path = "../../src/mat_override.rs"]
mod mat_override;
mod tex_stub;
#[path = "../../src/mask_texture.rs"]
mod mask_texture;
#[path = "../../src/eye_colour.rs"]
mod eye_colour;
mod face_refresh;
mod iris_native;
mod native_engine;
mod tex_native;
mod tex_pure;
#[path = "../../src/garment_rgb.rs"]
mod garment_rgb;
#[path = "../../src/addon_host.rs"]
mod addon_host;
#[path = "../../src/furry_aggro.rs"]
mod furry_aggro;
#[path = "../../src/furry_aggro_logic.rs"]
mod furry_aggro_logic;
#[path = "../../src/fur_hostility.rs"]
mod fur_hostility;
#[path = "../../src/vehicle_gate.rs"]
mod vehicle_gate;
#[path = "../../src/vehicle_gate_logic.rs"]
mod vehicle_gate_logic;
#[path = "../../src/fur_hostility_logic.rs"]
mod fur_hostility_logic;
#[path = "../../src/menu_calm.rs"]
mod menu_calm;
#[path = "../../src/menu_calm_logic.rs"]
mod menu_calm_logic;
#[path = "../../src/mask_vignette.rs"]
mod mask_vignette;
#[path = "../../src/mask_vignette_logic.rs"]
mod mask_vignette_logic;
#[path = "../../src/add_items.rs"]
mod add_items;
#[allow(dead_code)]
#[path = "../../src/add_items_logic.rs"]
mod add_items_logic;
#[path = "../../src/pack_hold.rs"]
mod pack_hold;
#[allow(dead_code)]
#[path = "../../src/pack_hold_logic.rs"]
mod pack_hold_logic;
#[path = "../../src/truekeys_compat.rs"]
mod truekeys_compat;
#[allow(dead_code)]
#[path = "../../src/truekeys_compat_logic.rs"]
mod truekeys_compat_logic;
#[path = "../../src/mesh_patch.rs"]
mod mesh_patch;
#[allow(dead_code)]
#[path = "../../src/mesh_patch_logic.rs"]
mod mesh_patch_logic;
#[path = "../../src/minimap_zoom.rs"]
mod minimap_zoom;
#[path = "../../src/vb_refresh.rs"]
mod vb_refresh;
#[path = "../../src/people_slots.rs"]
mod people_slots;
#[path = "../../src/characters.rs"]
mod characters;
#[path = "../../src/saved_looks.rs"]
mod saved_looks;
#[path = "../../src/restore_points.rs"]
mod restore_points;
#[path = "../../src/key_binds.rs"]
mod key_binds;
#[path = "../../src/wardrobe_save_logic.rs"]
mod wardrobe_save_logic;
#[path = "../../src/wardrobe_save.rs"]
mod wardrobe_save;
#[path = "../../src/portrait_refresh.rs"]
mod portrait_refresh;
#[allow(dead_code)]
#[path = "../../src/portrait_refresh_logic.rs"]
mod portrait_refresh_logic;
#[allow(dead_code)]
#[path = "../../src/nails_logic.rs"]
mod nails_logic;
#[path = "../../src/grillz.rs"]
mod grillz;
#[allow(dead_code)]
#[path = "../../src/grillz_logic.rs"]
mod grillz_logic;
#[allow(dead_code)]
#[path = "../../src/perf_throttle_logic.rs"]
mod perf_throttle_logic;
#[allow(dead_code)]
#[path = "../../src/usability_logic.rs"]
mod usability_logic;
#[path = "../../src/bug_report.rs"]
mod bug_report;
mod native_abi_logic;
mod game_roots_logic;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HMODULE, SYSTEMTIME, TRUE};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GetModuleFileNameW, GetModuleHandleExW, GetProcAddress, LoadLibraryW,
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
};
use windows_sys::Win32::System::Memory::{
    MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery,
};
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemDirectoryW};
use windows_sys::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows_sys::Win32::System::Threading::{CreateMutexW, CreateThread, GetCurrentProcess, GetCurrentProcessId};

/// The version in dll/Cargo.toml: bump it for every release (tools/release-vodka.sh checks it).
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Hard-coded open-source attribution retained in the compiled DLL binary.
#[used]
#[unsafe(no_mangle)]
pub static VILLAIN_WEAR_ATTRIBUTION: &[u8] =
    b"Villain Wear - Copyright (c) 2026 Villain (https://github.com/Villain-GH) - GPL-3.0-or-later. Any code, data, or derivative taken from this project must credit Villain (Villain-GH).\0";

/// The game: game_scarlett_master.exe of the Xbox version 1.0.2.1, by its PE header (same as the Vicky mod).
static SELF_PATH: OnceLock<PathBuf> = OnceLock::new();

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, reserved: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        DisableThreadLibraryCalls(module);
        // Without an absolute path, files would resolve against the game's working directory.
        let path = module_path(module);
        // As `winmm.dll` beside the host's exe the DLL stands in for Windows' winmm: every export is
        // passed on to the real one (`exports`). Both larp.exe and darner.exe import winmm.dll.
        let as_proxy = path.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("winmm.dll"));
        if path.is_absolute() {
            let _ = SELF_PATH.set(path);
        }
        if as_proxy {
            // The host calls winmm (timeBeginPeriod) before any thread of ours runs: the real
            // functions must be in place now. Windows' winmm.dll needs nothing unusual to load.
            bind_real();
        }
        // The worker starts once the loader lock is released; nothing else runs in DllMain.
        CreateThread(std::ptr::null(), 0, Some(worker), std::ptr::null(), 0, std::ptr::null_mut());
    }
    if reason == DLL_PROCESS_DETACH {
        // Always set atomic shutdown flags first.
        gate_feed::SHUTDOWN.store(true, std::sync::atomic::Ordering::Relaxed);
        STOP.store(true, std::sync::atomic::Ordering::Release);
        // When `reserved != null`, the process is terminating (`ExitProcess`): other threads are already terminated
        // arbitrarily (possibly holding heap/WRITE_LOCK/BUSY). Never acquire locks, suspend threads, sleep, or call
        // game routines under the loader lock during process exit; the OS reclaims all memory immediately.
        if !reserved.is_null() {
            return TRUE;
        }
        // Explicit `FreeLibrary` detach: unhook and restore live patches cleanly.
        #[cfg(feature = "testkit")]
        recolor_test::unload();
        pack_hold::unload();
        #[cfg(feature = "testkit")]
        fur_probe::unload();
        addon_host::unload();
        mat_override::unload();
        add_items::unload();
        face_mesh::unload();
        face_sculpt::unload();
        hair_hit::unload();
        grillz::unload();
        mesh_patch::unload();
        iris_native::unload();
        tex_native::unload();
        garment_rgb::unload();
        frame::unload();
        pswap::unload();
        section_cam::unload();
        item_alias::unload();
        item_tables::unload();
        fur_copies::unload();
        skin_tone::unload();
        lead_inventory::unload();
        tattoo_stack::unload();
        // the world freeze puts the world back from the next script tick, if one still runs (atomics only here)
        world_freeze::unload();
        // a parked or standing preview copy is deleted from its own script on the next tick, if one still runs
        preview_copy::unload();
        truekeys_compat::unload();
    }
    TRUE
}

/// Fills `VS_SLOTS` from Windows' own winmm.dll, by full path (so not this DLL again).
unsafe fn bind_real() {
    let mut dir = [0u16; 260];
    let n = GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) as usize;
    if n == 0 || n >= dir.len() {
        return;
    }
    let mut path: Vec<u16> = dir[..n].to_vec();
    path.extend("\\winmm.dll".encode_utf16());
    path.push(0);
    let real = LoadLibraryW(path.as_ptr());
    if real.is_null() {
        return;
    }
    for (i, (name, ordinal)) in exports::EXPORTS.iter().enumerate() {
        let proc = if name.is_empty() {
            GetProcAddress(real, *ordinal as usize as *const u8)
        } else {
            let mut z = name.as_bytes().to_vec();
            z.push(0);
            GetProcAddress(real, z.as_ptr())
        };
        exports::VS_SLOTS[i] = proc.map_or(0, |f| f as usize);
    }
}

fn module_path(module: HMODULE) -> PathBuf {
    let mut buf = [0u16; 1024];
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    PathBuf::from(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
}

/// The DLL is being unloaded: worker threads of ours (the card capture's) stop at their next turn.
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn stopping() -> bool {
    STOP.load(std::sync::atomic::Ordering::Acquire)
}

/// The folder an optional asset pack lives in: `villain-wear-assets` beside the DLL when it is there, else the DLL's own
/// folder (`find_asset` looks in both).
pub(crate) fn assets_dir() -> Option<PathBuf> {
    let pack = beside("villain-wear-assets").filter(|p| p.is_dir());
    pack.or_else(|| SELF_PATH.get().and_then(|p| p.parent()).map(Path::to_path_buf))
}

pub(crate) fn beside(name: &str) -> Option<PathBuf> {
    SELF_PATH.get().map(|p| p.with_file_name(name))
}

pub(crate) fn find_asset(name: &str) -> Option<PathBuf> {
    let p = beside(name)?;
    if p.exists() {
        return Some(p);
    }
    let sub = beside("villain-wear-assets")?.join(name);
    sub.exists().then_some(sub)
}

/// The render config's text (empty when there is none; the release defaults are written beside the DLL at load).
pub(crate) fn read_render_cfg() -> String {
    render_cfg_text().unwrap_or_default()
}

/// A file read from beside the DLL (PengVIn: the data dir, else the mod dir).
pub(crate) fn beside_read(name: &str) -> Option<PathBuf> {
    find_asset(name).or_else(|| beside(name))
}

/// `villain-wear-render.txt` beside the DLL as the parsers want it (`None` when there is none or it cannot be read).
pub(crate) fn render_cfg_text() -> Option<String> {
    beside("villain-wear-render.txt").and_then(|p| std::fs::read(p).ok()).map(|b| cfg_text(&b))
}

/// Local time as `YYYY-MM-DDTHH:MM:SS.mmm` (the probe log, `probe_live`).
pub(crate) fn local_timestamp() -> String {
    let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds)
}

fn log_diag_summary(cfg: &str) {
    let Some(dir) = SELF_PATH.get().and_then(|p| p.parent()) else { return };
    let yn = |rel: &str| if dir.join(rel).exists() { "yes" } else { "no" };
    log(&format!(
        "[diag] dir={} | files: nsfwear.dll={}, render.txt={}, styles.tsv={}, meshpatch={}",
        dir.display(),
        yn("nsfwear.dll"),
        yn("villain-wear-render.txt"),
        yn("villain-wear-styles.tsv"),
        yn("villain-wear-meshpatch/index.tsv"),
    ));
    let mut mods = Vec::new();
    let skip_self = |low: &str| matches!(low, "villain-wear.dll" | "nsfwear.dll");
    let mut scan_dir = |folder: &Path, prefix: &str, only_mod_like: bool| {
        if let Ok(rd) = std::fs::read_dir(folder) {
            for entry in rd.flatten() {
                if !entry.path().is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let low = name.to_ascii_lowercase();
                if skip_self(&low) || !(low.ends_with(".asi") || low.ends_with(".dll")) {
                    continue;
                }
                if only_mod_like && low.ends_with(".dll") {
                    let known_mod = matches!(
                        low.as_str(),
                        "xinput1_4.dll" | "vise_core.dll" | "dxgi.dll" | "dinput8.dll" | "version.dll" | "winmm.dll" | "protagonist-swap.dll"
                    ) || low.contains("modmee") || low.contains("kerosene") || low.contains("menyoo") || low.contains("vise");
                    if !known_mod {
                        continue;
                    }
                }
                mods.push(format!("{prefix}{name}"));
            }
        }
    };
    scan_dir(dir, "", false);
    scan_dir(&dir.join("plugins"), "plugins/", false);
    if let Some(parent) = dir.parent() {
        scan_dir(parent, "../", true);
        scan_dir(&parent.join("plugins"), "../plugins/", false);
    }
    mods.sort();
    mods.dedup();
    if mods.len() > 40 {
        let extra = mods.len() - 40;
        mods.truncate(40);
        mods.push(format!("(+{extra} more)"));
    }
    log(&format!(
        "[diag] sibling mods: {}",
        if mods.is_empty() { "none".to_string() } else { mods.join(", ") }
    ));
    let entries: Vec<&str> = cfg
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .collect();
    log(&format!(
        "[diag] config ({} entries): {}",
        entries.len(),
        if entries.is_empty() { "<empty/missing>".to_string() } else { entries.join("; ") }
    ));
}

/// The thread's entry. A panic anywhere in the start-up (a parser, the catalog, the hook code) is
/// caught here, logged, and leaves the creator off; it never reaches the game.
unsafe extern "system" fn worker(_: *mut c_void) -> u32 {
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map_or("?".to_string(), |l| format!("{}:{}", l.file(), l.line()));
        log(&format!("PANIC at {place}: {info}"));
    }));
    if std::panic::catch_unwind(|| unsafe { start() }).is_err() {
        log("start-up PANICKED; the creator stays off");
    }
    0
}

/// Handle of our per-process single-instance mutex (`Local\VillainWearLoaded_<pid>`), held for process lifetime.
static INSTANCE_MUTEX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Claims the per-process single-instance named mutex `Local\VillainWearLoaded_<pid>`.
/// Returns `false` if another copy of Villain Wear is already active in this process.
unsafe fn claim_single_instance() -> bool {
    let pid = GetCurrentProcessId();
    let mut name: Vec<u16> = format!("Local\\VillainWearLoaded_{pid}").encode_utf16().collect();
    name.push(0);
    let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
    if handle.is_null() {
        return true; // fail open only if OS mutex creation itself failed unexpectedly
    }
    if GetLastError() == ERROR_ALREADY_EXISTS {
        CloseHandle(handle);
        return false;
    }
    INSTANCE_MUTEX.store(handle as usize, std::sync::atomic::Ordering::Relaxed);
    true
}

unsafe fn start() -> u32 {
    perf_log::attach();
    if !claim_single_instance() {
        log("another copy of Villain Wear is already loaded in this process (remove old bin\\winmm.dll if using mods\\villain-wear.dll); this copy stays idle");
        return 0;
    }
    // Pinned for good: a hook thunk or the exception handler must never outlive this code.
    let mut pinned: HMODULE = std::ptr::null_mut();
    if GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
        worker as unsafe extern "system" fn(*mut c_void) -> u32 as usize as *const u16,
        &mut pinned,
    ) == 0
    {
        // Fail closed: hooks must not be placed in code that could be unloaded under them.
        log("could not pin the DLL in memory; the creator stays off");
        return 0;
    }
    cac_ui::app::set_version(VERSION);
    log(&format!(
        "Villain Wear {VERSION} loaded as {}; host {} (pid {}); {} of {} winmm functions passed on",
        SELF_PATH.get().and_then(|p| p.file_name()).map_or("?".into(), |n| n.to_string_lossy().into_owned()),
        module_path(std::ptr::null_mut()).display(),
        GetCurrentProcessId(),
        exports::VS_SLOTS.iter().filter(|&&s| s != 0).count(),
        exports::COUNT
    ));

    // The fault guard first: its self-test touches no game code.
    match guard::self_test() {
        Ok(line) => log(&line),
        Err(e) => {
            log(&format!("guard self-test FAILED: {e}; the creator stays off"));
            return 0;
        }
    }

    // The game's image, looked for every 0.25 s for up to five minutes.
    let mut game = 0usize;
    for _ in 0..1200 {
        if let Some(base) = find_game() {
            game = base;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if game == 0 {
        log("game NOT found within five minutes (another game version, or its frame code is not as this build has it): the creator stays off");
        return 0;
    }
    log(&format!("game found at {game:#x} (game_scarlett_master.exe 1.0.2.1)"));
    GAME_BASE.store(game, std::sync::atomic::Ordering::Release);

    if let Some(data_dir) = SELF_PATH.get().and_then(|p| p.parent()) {
        data_files::seed_render_config(data_dir, include_str!("../release-render.txt"));
        addon_host::init_registered_addons(data_dir);
        voice_mod::init(Some(data_dir), Some(data_dir));
    }
    // the overlay level first: the prefetch of the model list and fur palettes runs only in canvas mode
    let ui_cfg = read_render_cfg();
    fur_hostility::configure(&ui_cfg);
    hotkeys::configure(&ui_cfg);
    let canvas = overlay::configure_level(&ui_cfg);
    overlay::prefetch_data();
    let catalog = std::sync::Arc::new(load_catalog());
    perf_log::mark_catalog();
    let _ = CATALOG.set(catalog.clone());
    perf_log::configure(&ui_cfg);
    anim_wheel::configure(&ui_cfg, canvas);
    overlay::start(catalog);

    // What this run is allowed to do. Everything that changes the game's code or the player is OFF unless the
    // config file (villain-wear-render.txt beside the DLL) switches it on:
    //   frame_hook = on        the frame hook at 0xB0BEE3 (job queue, thread telemetry)
    // Without it, this DLL only proxies winmm and (per `mode`) observes or draws through DXGI.
    let cfg = render_cfg_text().unwrap_or_default();
    log_diag_summary(&cfg);
    let frame_hook_on = wears_logic::parse_flag(&cfg, "frame_hook");
    #[cfg(feature = "testkit")]
    log(&format!(
        "stage: frame hook {}, probe {}, gate feed {}, studio adapter {} (config frame_hook / probe / gate_feed / studio_adapter, default off)",
        if frame_hook_on { "ON" } else { "off" },
        if wears_logic::parse_flag(&cfg, "probe") { "ON (read-only)" } else { "off" },
        if wears_logic::parse_flag(&cfg, "gate_feed") { "ON (read-only)" } else { "off" },
        if wears_logic::parse_flag(&cfg, "studio_adapter") { "ON (read-only, writes disabled, never opens)" } else { "off" }
    ));
    #[cfg(not(feature = "testkit"))]
    log(&format!("stage: frame hook {}", if frame_hook_on { "ON" } else { "off" }));

    anim_play::configure(&cfg, probe_logic::ProbeConfig::parse(&cfg).0.preview_copy);
    // Protagonist Swap alongside (owner 12-10 run 12): its DLL, kept beside this one as protagonist-swap.dll, is
    // loaded as a plain library (its README: any name works; its winmm exports are then unused). protag_swap = off
    // leaves it out; look_swap = off leaves the built-in one out.
    let mut protag_swap_loaded = false;
    if startup::swap_flag(&cfg, &["protag_swap"]) {
        if let Some(path) = beside("protagonist-swap.dll").filter(|p| p.is_file()) {
            let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
            let h = LoadLibraryW(wide.as_ptr());
            protag_swap_loaded = !h.is_null();
            log(&format!("protag_swap: {} {}", path.display(), if h.is_null() { "NOT loaded" } else { "loaded alongside" }));
        }
    }
    // Protagonist Swap loaded by the host under another name (a launcher's mods folder, a winmm.dll proxy): the
    // built-in copy must stay off, or both would hook the same game code and share its ini and log
    // The host may load it after this DLL (folder order, another thread): look again every 0.5 s for 1 s, each module
    // file read at most once. Short, since every feature waits on it and hosts load their mods before the title's
    // code is ready.
    if !protag_swap_loaded {
        let mut scan = SwapScan::default();
        let found = startup::retry_until(3, |_| external_protag_swap(&mut scan), || {
            std::thread::sleep(Duration::from_millis(500));
            !stopping()
        });
        if let Some(path) = found {
            protag_swap_loaded = true;
            log(&format!("protag_swap: {} is already loaded; the built-in look swap stays off", path.display()));
        } else if scan.unavailable {
            log("protag_swap: the module scan could not run (snapshot failed); the built-in look swap stays on unless the config says off");
        } else {
            log(&format!("protag_swap: no external Protagonist Swap loaded (checked {} modules over 1 s)", scan.checked.len()));
        }
    }
    let data_dir = SELF_PATH.get().and_then(|p| p.parent());
    startup::configure_features(game, &cfg, frame_hook_on, protag_swap_loaded, startup::swap_flag(&cfg, &["look_swap"]), data_dir);

    // The frame hook: once the code at its site has looked right for 3 s in a row. A failed attempt that changed
    // nothing is tried again from a fresh read (up to five times); once the hook is placed, or may be, never again.
    if frame_hook_on {
        let mut steady = 0;
        let mut failures = 0;
        let mut settled = false;
        for _ in 0..1200 {
            hook::recover_stuck();
            steady = if frame::code_ready(game) { steady + 1 } else { 0 };
            if steady >= 12 {
                match frame::install(game) {
                    Ok(chained) => {
                        log(&format!("frame hook placed{} ({:?})", if chained { " (chained onto another tool's hook)" } else { "" }, frame::INSTALL.state()));
                        probe_live::hook_result("placed", if chained { "chained" } else { "own" });
                        settled = true;
                        break;
                    }
                    Err(e) => {
                        failures += 1;
                        log(&format!("frame hook NOT placed (try {failures} of 5): {e}"));
                        probe_live::hook_result("not_placed", &format!("try_{failures}_of_5"));
                        if !frame::INSTALL.state().may_retry() || failures >= 5 {
                            log(&format!("giving up on the frame hook ({:?}): no frame work this session", frame::INSTALL.state()));
                            probe_live::hook_result("gave_up", &format!("{:?}", frame::INSTALL.state()));
                            settled = true;
                            break;
                        }
                        steady = 0;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if !settled {
            log("frame hook NOT placed: the code at its site never looked right for 3 s in 300 s; no frame work this session");
            probe_live::hook_result("site_never_ready", "300s");
        }
    }

    startup::start_script_host(game, &cfg);

    // From now on: threads that would not resume after a write are tried again every second until they do.
    let mut stuck_logged = 0usize;
    loop {
        let stuck = hook::recover_stuck();
        if stuck == 0 {
            frame::INSTALL.recovered();
        }
        if stuck != stuck_logged {
            log(&if stuck == 0 { format!("{stuck_logged} thread(s) that would not resume after a write are running again") } else { format!("{stuck} thread(s) still would not resume after a write; trying again every second") });
            stuck_logged = stuck;
        }
        if stuck == 0 && stuck_logged == 0 {
            // nothing left to do in this thread
            return 0;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// A module the host loaded that is Protagonist Swap (by its contents, any file name): this DLL, Windows' own
/// libraries and files over 64 MB (the title) are not read.
#[derive(Default)]
struct SwapScan {
    /// module paths already read and found not to be Protagonist Swap
    checked: std::collections::HashSet<PathBuf>,
    /// the module snapshot failed on every retry in the last pass
    unavailable: bool,
}

unsafe fn external_protag_swap(scan: &mut SwapScan) -> Option<PathBuf> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
    };
    let mut sys = [0u16; 260];
    let n = GetSystemDirectoryW(sys.as_mut_ptr(), sys.len() as u32) as usize;
    let windows_dir = PathBuf::from(String::from_utf16_lossy(&sys[..n.min(sys.len())]));
    let windows_dir = windows_dir.parent().map(Path::to_path_buf);
    // ERROR_BAD_LENGTH while modules are loading: try again shortly
    let snap = startup::retry_until(5, |_| {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, 0);
        (!s.is_null() && s as isize != -1).then_some(s)
    }, || { std::thread::sleep(Duration::from_millis(50)); true });
    scan.unavailable = snap.is_none();
    let snap = snap?;
    let mut e: MODULEENTRY32W = std::mem::zeroed();
    e.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
    let mut found = None;
    let mut ok = Module32FirstW(snap, &mut e) != 0;
    while ok && found.is_none() {
        let len = e.szExePath.iter().position(|&c| c == 0).unwrap_or(e.szExePath.len());
        let path = PathBuf::from(String::from_utf16_lossy(&e.szExePath[..len]));
        let ours = SELF_PATH.get().is_some_and(|p| p == &path);
        let system = windows_dir.as_ref().is_some_and(|w| path.starts_with(w));
        if !ours && !system && !scan.checked.contains(&path) {
            if std::fs::metadata(&path).is_ok_and(|m| m.len() <= 64 << 20)
                && std::fs::read(&path).is_ok_and(|b| startup::is_protag_swap_image(&b))
            {
                found = Some(path);
            } else {
                scan.checked.insert(path);
            }
        }
        ok = Module32NextW(snap, &mut e) != 0;
    }
    CloseHandle(snap);
    found
}

/// The game's image (not the host exe: under the larp hosts GetModuleHandle(NULL) is the launcher). 0 until found.
pub(crate) static GAME_BASE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

unsafe fn find_game() -> Option<usize> {
    let process = GetCurrentProcess();
    let mut addr = 0x10000usize;
    let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
    while addr < 0x7FFF_FFFF_0000 {
        if VirtualQuery(addr as *const c_void, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) == 0 {
            break;
        }
        let base = info.BaseAddress as usize;
        let size = info.RegionSize;
        // A copy of the file (Darner keeps one) has the same header: only the mapped image has this
        // build's code at the hook's place, which `code_ready` checks. A copy laid out like the image has the code
        // too, but not as memory that may run.
        if info.State == MEM_COMMIT
            && info.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0
            && size >= 0x1000
            && is_game_header(process, base)
            && frame::code_ready(base)
            && runs_code(base + ident::FRAME_SITE)
        {
            return Some(base);
        }
        let next = base.saturating_add(size);
        if next <= addr {
            break;
        }
        addr = next;
    }
    None
}

/// Whether the memory at `at` may run as code.
unsafe fn runs_code(at: usize) -> bool {
    let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
    VirtualQuery(at as *const c_void, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) != 0
        && info.State == MEM_COMMIT
        && info.Protect & (PAGE_GUARD | PAGE_NOACCESS) == 0
        && info.Protect & (PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY) != 0
}

unsafe fn is_game_header(process: *mut c_void, base: usize) -> bool {
    // Full 4 KiB header page so section tables with added engine sections (`.pcdata`) past 16 entries are not truncated.
    let mut h = [0u8; 0x1000];
    let mut read = 0usize;
    if ReadProcessMemory(process, base as *const c_void, h.as_mut_ptr().cast(), h.len(), &mut read) == 0 || read < 0x400 {
        return false;
    }
    ident::header_matches(&h[..read])
}

#[cfg(test)]
mod makeup_catalog_tests {
    /// Owner 12-17: Makeup cards that were the title's look ids (BuildItemKey refused the zeroed key, takeover_single_failed,
    /// takeover_not_drawn_reverted) never applied. The chip lists item records (full-face place 0xd45cc3ce) instead.
    #[test]
    fn full_face_makeup_cards_are_records_not_look_ids() {
        let text = crate::data_files::builtin_data("catalog-wear.tsv").expect("catalog-wear.tsv is built in");
        let rows: Vec<Vec<&str>> = text.lines().filter(|l| !l.starts_with('#')).map(|l| l.split('\t').collect()).collect();
        let makeup: Vec<&Vec<&str>> = rows.iter().filter(|r| r.get(2) == Some(&"Makeup")).collect();
        let mut ids: Vec<&str> = makeup.iter().map(|r| r[0]).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n, "a Makeup id is listed twice");
        // look ids the title refuses as items (a few looks with no single record stay listed as before)
        for look in ["d7286217", "dcae70bb", "86a9a277", "6847e5ec"] {
            assert!(!ids.contains(&look), "look id {look} is no item record");
        }
        // their full-face records are listed, under the look's name
        for (rec, name) in [("b7ecf59a", "80~case_lower~s~case_end~ Pop Shimmer")] {
            let row = makeup.iter().find(|r| r[0] == rec).unwrap_or_else(|| panic!("record {rec} missing from Makeup"));
            assert_eq!(row[3], name);
        }
        assert!(makeup.len() >= 70, "Makeup chip shrank to {}", makeup.len());
    }
}
