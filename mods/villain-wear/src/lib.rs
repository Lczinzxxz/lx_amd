//! Villain Wear ported natively to PengVIn (Linux + Vulkan, Native Mod ABI v1.1).
//! Author: Villain (Villain-GH) <https://github.com/Villain-GH>

#![allow(dead_code, non_snake_case, static_mut_refs, unsafe_op_in_unsafe_fn, clippy::all)]

pub const AUTHOR_CREDIT: &str = "Villain Wear by Villain (Villain-GH) <https://github.com/Villain-GH> — GPL-3.0-or-later. Any reuse or derivative must credit Villain (Villain-GH).";
#[used]
pub static AUTHOR_CREDIT_BYTES: &[u8] = b"Villain Wear by Villain (Villain-GH) <https://github.com/Villain-GH> - GPL-3.0-or-later\0";

mod hotkeys;
mod platform;
mod perf_log;
mod data_files;
#[cfg(feature = "testkit")]
pub(crate) use data_files::add_heights;
pub(crate) use data_files::{
    append_beside, catalog, catalog_category, cfg_text, has_hat_hair, headwear_hair_var, log, no_default_var,
    protag_swap_body_theirs, protag_swap_dress, read_beside, read_data_or_builtin, write_beside_atomic, CATALOG,
    PEOPLE_PIECES, PROTAG_SWAP_LOADED, STORY_CAST,
};
use data_files::{load_catalog, STYLES_FILE};
mod title_pause;
mod ident;
mod install_state;
mod input;
mod render;
mod frame;
mod guard;
mod hook;
mod live;
mod controls;
mod overlay;
mod probe_live;
mod probe_logic;
mod parlor_logic;
mod parlor;
mod gate_feed;
#[cfg(feature = "testkit")]
mod live_world;
#[cfg(feature = "testkit")]
mod studio_link;
mod wears;
mod pswap;
mod wears_logic;
mod dress_gate;
mod dress_gate_logic;
mod tail_hook_logic;
mod config_audit_logic;
mod garment_studio_logic;
mod mem;
mod preview_copy;
mod anim_play;
mod anim_wheel;
mod coll_dress;
mod body_split;
mod body_split_logic;
mod os;
mod outfits;
mod outfits_logic;
mod player_wear;
mod player_wear_logic;
mod model_swap;
mod lead_inventory;
mod tattoo_stack;
mod kept_look_logic;
mod target;
mod target_logic;
mod kero_npc;
mod kero_npc_logic;
mod section_cam;
mod body_shape;
mod size_guard;
mod hair_hit;
mod hair_hit_logic;
mod fitness;
mod story_body;
mod story_body_logic;
mod face_sculpt;
mod hair_colour;
mod skin_tone;
mod skin_tone_logic;
mod skin_match_logic;
mod walk_style;
mod body_presets;
mod strand_zones_logic;
mod hair_map_logic;
mod noon;
mod world_freeze;
mod world_freeze_logic;
mod dnd;
mod dnd_logic;
mod nails_cam_logic;
mod appearance;
mod appearance_logic;
mod cam_frame;
mod capture;
mod handler_check;
mod view_code;
mod appearance_ops;
mod appearance_ops_logic;
mod undress;
mod voice_mod;
mod undress_logic;
mod unwearable;
mod focus_session;
mod script_host;
mod startup;
mod vise_link;
mod dropped;
mod fur_copies;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod fur_larp_logic;
#[cfg(target_os = "linux")]
mod fur_larp;
mod mat_override;
mod mask_texture;
mod pengvin_mask;
mod eye_colour;
mod addon_events;
mod addon_host;
mod furry_aggro;
mod furry_aggro_logic;
mod fur_hostility;
mod vehicle_gate;
mod vehicle_gate_logic;
mod fur_hostility_logic;
mod menu_calm;
mod menu_calm_logic;
mod mask_vignette;
mod mask_vignette_logic;
mod add_items;
mod add_items_logic;
mod pack_hold;
mod pack_hold_logic;
mod mesh_patch;
mod mesh_patch_logic;
mod minimap_zoom;
mod vb_refresh;
mod people_slots;
mod characters;
mod saved_looks;
mod restore_points;
mod key_binds;
mod wardrobe_save_logic;
mod wardrobe_save;
mod portrait_refresh_logic;
mod portrait_refresh;
mod nails_logic;
mod grillz_logic;
mod item_alias;
mod item_alias_sites;
mod item_tables;
mod item_tables_logic;
mod grillz;
mod garment_rgb;
mod face_mesh;
mod perf_throttle_logic;
mod usability_logic;
mod bug_report;
mod truekeys_compat;
mod truekeys_compat_logic;

/// Windows-only pure checks, run by the Linux test build (the DLL crate's tests do not run on the build host).
#[cfg(test)]
#[path = "../windows/src/native_abi_logic.rs"]
mod native_abi_logic;
#[cfg(test)]
#[path = "../windows/src/game_roots_logic.rs"]
mod game_roots_logic;

#[cfg(feature = "testkit")]
mod testkit;
#[cfg(feature = "testkit")]
pub(crate) use testkit::{
    card_capture, card_capture_logic, card_player, card_player_logic, fur_capture, fur_probe, fur_probe_logic,
    native_trace, native_trace_logic, owner_input_logic, photo_spot, photo_spot_logic, probe, recolor_logic, recolor_test, shop_cam_log, shop_cam_logic,
    test_suite, test_suite_logic, tint_test,
};

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use pengvin_mod::input::Pad;
use pengvin_mod::{Host, LogLevel, NativeMod};

/// The version in Cargo.toml (kept equal to mod.toml by a test): bump both for every release.
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (pengvin-abi-v1.1)");

#[used]
pub static VILLAIN_WEAR_ATTRIBUTION: &[u8] =
    b"Villain Wear - Copyright (c) 2026 Villain (https://github.com/Villain-GH) - GPL-3.0-or-later.\0";

pub(crate) static GAME_BASE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

static HOST: OnceLock<Host> = OnceLock::new();
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static MOD_DIR: OnceLock<PathBuf> = OnceLock::new();
static ASSETS: OnceLock<PathBuf> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);

pub(crate) fn host() -> Option<Host> {
    HOST.get().copied()
}

pub(crate) fn data_dir() -> Option<&'static Path> {
    DATA_DIR.get().map(PathBuf::as_path)
}

pub(crate) fn mod_dir() -> Option<&'static Path> {
    MOD_DIR.get().map(PathBuf::as_path)
}

pub(crate) fn assets_dir() -> Option<&'static PathBuf> {
    ASSETS.get()
}

pub(crate) fn stopping() -> bool {
    STOP.load(Ordering::Acquire)
}

/// Derives `<mods_root>` when `data_dir` follows the native loader layout
/// `<mods_root>/.pengvin/data/<mod-id>`.
pub(crate) fn mods_root_from_data_dir(data_dir: &Path) -> Option<&Path> {
    let data_parent = data_dir.parent()?;
    if data_parent.file_name().and_then(|n| n.to_str()) != Some("data") {
        return None;
    }
    let state_parent = data_parent.parent()?;
    if state_parent.file_name().and_then(|n| n.to_str()) != Some(".pengvin") {
        return None;
    }
    state_parent.parent().filter(|p| !p.as_os_str().is_empty())
}

/// Legacy default Villain Wear folder (`~/.local/share/PengVIn/saves/villain-wear`), honored as a
/// read-only fallback so existing drop-in asset packs keep working without moving files.
fn legacy_saves_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("PengVIn/saves/villain-wear"))
}

/// Resolves where the optional two-part asset pack (`villain-wear-styles.tsv` and
/// `villain-wear-meshpatch/index.tsv`) lives, requiring both parts together in one folder so
/// partial files or stray configs in `mods_root` are never picked up.
pub(crate) fn asset_root_with_legacy(
    data: &Path,
    mod_dir: Option<&Path>,
    mods: Option<&Path>,
    legacy: Option<&Path>,
) -> PathBuf {
    let complete = |dir: &Path| {
        dir.join(STYLES_FILE).is_file()
            && dir.join(mesh_patch_logic::DIR).join(mesh_patch_logic::INDEX).is_file()
    };
    if complete(data) {
        return data.to_path_buf();
    }
    if let Some(m) = mod_dir {
        if complete(m) {
            return m.to_path_buf();
        }
    }
    if let Some(mods) = mods {
        if complete(mods) {
            return mods.to_path_buf();
        }
        let pack = mods.join("villain-wear-assets");
        if complete(&pack) {
            return pack;
        }
    }
    if let Some(legacy) = legacy {
        if complete(legacy) {
            return legacy.to_path_buf();
        }
    }
    data.to_path_buf()
}

fn asset_root(data: &Path, mod_dir: Option<&Path>, mods: Option<&Path>) -> PathBuf {
    let legacy = legacy_saves_dir();
    asset_root_with_legacy(data, mod_dir, mods, legacy.as_deref())
}

/// Resolves a read-only config or override file by checking `data_dir` first, then `mod_dir`.
/// Never searches `mods_root` so stray settings in the mods folder are not imported.
pub(crate) fn resolve_read_path(
    data_dir: Option<&Path>,
    mod_dir: Option<&Path>,
    name: &str,
) -> Option<PathBuf> {
    if let Some(d) = data_dir {
        let p = d.join(name);
        if p.exists() {
            return Some(p);
        }
    }
    if let Some(m) = mod_dir {
        let p = m.join(name);
        if p.exists() {
            return Some(p);
        }
    }
    data_dir.or(mod_dir).map(|d| d.join(name))
}

/// User-writable path under `host.data_dir()`.
pub(crate) fn beside(name: &str) -> Option<PathBuf> {
    DATA_DIR.get().map(|d| d.join(name))
}

/// Read-only asset / override path: checks `host.data_dir()` first, then falls back to `host.mod_dir()`.
pub(crate) fn beside_read(name: &str) -> Option<PathBuf> {
    resolve_read_path(data_dir(), mod_dir(), name)
}

/// Reads `villain-wear-render.txt` from `data_dir` or `mod_dir`, falling back to shipped
/// `release-render.txt` or the embedded default render config.
pub(crate) fn read_render_cfg() -> String {
    for name in ["villain-wear-render.txt", "release-render.txt"] {
        if let Some(text) = beside_read(name).and_then(|p| std::fs::read(p).ok()) {
            return cfg_text(&text);
        }
    }
    DEFAULT_RENDER_CONFIG.to_owned()
}

/// Registers an external Villain Wear extension `.so` initializer.
pub fn register_addon(dir: PathBuf, init_fn: addon_host::WearAddonInitFn) {
    addon_host::register_addon(dir, init_fn);
}

pub(crate) fn local_timestamp() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let sub = dur.subsec_millis();
    if let Some([year, mon, day, h, m, s]) = os::local(dur.as_secs()) {
        format!("{year:04}-{mon:02}-{day:02}T{h:02}:{m:02}:{s:02}.{sub:03}")
    } else {
        let s_day = (dur.as_secs()) % 86400;
        format!(
            "1970-01-01T{:02}:{:02}:{:02}.{sub:03}",
            s_day / 3600,
            (s_day % 3600) / 60,
            s_day % 60
        )
    }
}

/// True while the Wear studio owns input (the menu is open).
pub fn studio_open() -> bool {
    input::hooks::studio_open()
}

static POST_ADDON_STARTED: OnceLock<()> = OnceLock::new();
static PREBOOT_OK: AtomicBool = AtomicBool::new(false);

/// Finishes catalog, overlay, and animation startup once cross-mod add-on discovery has settled.
/// Triggered via the 2-hop `"villain_wear:startup_barrier"` event during `pengvin-loader`'s
/// post-entry init drain (before the title starts), with `tick()` as a fallback safety net.
pub(crate) fn finish_startup_after_addons() {
    if !PREBOOT_OK.load(Ordering::Acquire) {
        return;
    }
    if POST_ADDON_STARTED.set(()).is_err() {
        return;
    }
    if let Some(data_dir) = DATA_DIR.get() {
        addon_host::init_registered_addons(data_dir);
    }
    overlay::prefetch_data();
    let catalog = std::sync::Arc::new(load_catalog());
    perf_log::mark_catalog();
    let _ = CATALOG.set(catalog.clone());
    overlay::start(catalog);
    let cfg = read_render_cfg();
    let (probe_cfg, _) = probe_logic::ProbeConfig::parse(&cfg);
    anim_play::configure(&cfg, probe_cfg.preview_copy);
}

unsafe fn install(host: Host, data_dir: PathBuf) {
    perf_log::attach();
    let game = host.title_base();
    let _ = ASSETS.set(asset_root(&data_dir, mod_dir(), mods_root_from_data_dir(&data_dir)));
    let _ = DATA_DIR.set(data_dir.clone());
    log(AUTHOR_CREDIT);
    log(&format!(
        "Villain Wear {VERSION} starting (data_dir={}, mod_dir={})",
        data_dir.display(),
        mod_dir().map_or_else(|| "<none>".to_owned(), |p| p.display().to_string())
    ));

    cac_ui::app::set_version(env!("CARGO_PKG_VERSION"));
    GAME_BASE.store(game, Ordering::Release);
    data_files::seed_render_config(&data_dir, DEFAULT_RENDER_CONFIG);
    PREBOOT_OK.store(true, Ordering::Release);
    addon_host::init_registered_addons(&data_dir);

    let cfg = read_render_cfg();
    perf_log::configure(&cfg);
    let canvas = overlay::configure_level(&cfg);
    anim_wheel::configure(&cfg, canvas);
    let frame_hook_on = wears_logic::parse_flag(&cfg, "frame_hook");

    let data_dir = DATA_DIR.get().map(PathBuf::as_path);
    voice_mod::init(mod_dir(), data_dir);
    startup::configure_features(game, &cfg, frame_hook_on, false, parse_builtin_swap(&cfg), data_dir);

    if frame_hook_on && frame::code_ready(game) {
        match frame::install(game) {
            Ok(chained) => {
                log(&format!("frame hook placed (chained={chained})"));
                probe_live::hook_result("placed", if chained { "chained" } else { "own" });
            }
            Err(e) => {
                log(&format!("frame hook NOT placed: {e}"));
                probe_live::hook_result("not_placed", &e);
            }
        }
    }

    startup::start_script_host(game, &cfg);
}

const DEFAULT_RENDER_CONFIG: &str = include_str!("../release-render.txt");

/// Whether the built-in Protagonist Swap (`pswap`) is enabled for this session.
/// PengVIn has no external Protagonist Swap: `look_swap` and `protag_swap` both switch the built-in one.
pub(crate) fn parse_builtin_swap(cfg: &str) -> bool {
    startup::swap_flag(cfg, &["look_swap", "protag_swap"])
}

// ---------------------------------------------------------------- Native Mod ABI v1.1 Entrypoint

pub struct VillainWearMod {
    host: Host,
}

impl NativeMod for VillainWearMod {
    const HAS_OVERLAY: bool = false;
    const HAS_KEY_LISTENER: bool = true;
    const HAS_MOUSE_LISTENER: bool = true;
    const HAS_GAMEPAD_LISTENER: bool = true;

    fn init(host: Host) -> Result<Self, String> {
        host.memory_ext().run_guarded(|| ()).map_err(|_| "PengVIn could not enable fault recovery for this mod.")?;
        let _ = HOST.set(host);
        let data_dir = PathBuf::from(host.data_dir());
        let mod_dir = PathBuf::from(host.mod_dir());
        if !data_dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(&data_dir);
            let _ = DATA_DIR.set(data_dir);
        }
        if !mod_dir.as_os_str().is_empty() {
            let _ = MOD_DIR.set(mod_dir);
        }
        Ok(Self { host })
    }

    fn register(&self, host: Host) -> Result<(), String> {
        addon_events::subscribe_events(host);
        let dir = DATA_DIR
            .get()
            .cloned()
            .unwrap_or_else(|| PathBuf::from(host.data_dir()));
        hook::set_preboot(true);
        unsafe {
            install(host, dir);
        }
        hook::set_preboot(false);
        Ok(())
    }

    fn tick(&self, _frame: u32, _dt: f64, _player_ready: bool) {
        os::ticks_here();
        finish_startup_after_addons();
        input::hooks::block_title_if_open();
    }

    fn on_key(&self, vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool {
        input::hooks::handle_key(vk, down, repeats, modifiers)
    }

    fn on_mouse(&self, buttons: u8, dx: i32, dy: i32, wheel: i32) -> bool {
        input::hooks::handle_mouse(buttons, dx, dy, wheel)
    }

    fn on_gamepad(&self, slot: u32, connected: bool, pad: &mut Pad) -> u32 {
        input::hooks::handle_gamepad(slot, connected, pad)
    }

    fn shutdown(&self) {
        crate::gate_feed::SHUTDOWN.store(true, Ordering::Release);
        STOP.store(true, Ordering::Release);
        render::dxgi_hook::uninstall();
        capture::shutdown();
        vise_link::shutdown();
        addon_events::shutdown();
        addon_host::unload();
        mat_override::shutdown();
        // their patches of the title's memory go back before the code that made them is gone (the same set as the
        // Windows DLL_PROCESS_DETACH path in windows/src/lib.rs; `unload_parity_tests` keeps the two in step)
        #[cfg(feature = "testkit")]
        testkit::recolor_test::unload();
        #[cfg(feature = "testkit")]
        testkit::fur_probe::unload();
        pack_hold::unload();
        add_items::unload();
        face_mesh::unload();
        face_sculpt::unload();
        hair_hit::unload();
        grillz::unload();
        mesh_patch::unload();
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
        world_freeze::unload();
        preview_copy::unload();
        truekeys_compat::unload();
        input::hooks::on_close();
        self.host.log(LogLevel::Info, "Villain Wear stopped");
    }
}

pengvin_mod::declare_mod!(VillainWearMod);

#[cfg(test)]
mod builtin_swap_tests {
    use super::{asset_root_with_legacy, mods_root_from_data_dir, parse_builtin_swap, resolve_read_path};

    #[test]
    fn protag_swap_and_look_swap_disable_case_insensitively() {
        assert!(parse_builtin_swap(""));
        for line in [
            "protag_swap = off",
            "PROTAG_SWAP = OFF",
            "protag_swap=0",
            "protag_swap = false",
            "Protag_Swap = No # comment",
            "look_swap = off",
            "LOOK_SWAP = FALSE",
            "look_swap = 0",
            "look_swap = no",
        ] {
            assert!(!parse_builtin_swap(line), "expected off for {line:?}");
        }
        assert!(parse_builtin_swap("# protag_swap = off\n"));
        assert!(parse_builtin_swap("protag_swap = off\nprotag_swap = on\n"));
        assert!(!parse_builtin_swap("look_swap = on\nprotag_swap = off\n"));
    }

    #[test]
    fn config_with_a_byte_order_mark_or_ansi_bytes_keeps_every_key() {
        let mut bytes = b"\xef\xbb\xbfnsfw = off\n# caf\xe9 (ANSI)\nmode = canvas\n".to_vec();
        let text = super::cfg_text(&bytes);
        assert_eq!(crate::wears_logic::parse_value(&text, "nsfw").as_deref(), Some("off"));
        assert_eq!(crate::wears_logic::parse_value(&text, "mode").as_deref(), Some("canvas"));
        bytes.drain(..3);
        assert_eq!(crate::wears_logic::parse_value(&super::cfg_text(&bytes), "nsfw").as_deref(), Some("off"));
    }

    #[test]
    fn the_default_render_config_seeds_once_and_preserves_existing() {
        let dir = std::env::temp_dir().join(format!(
            "villain-wear-seed-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("villain-wear-render.txt");

        super::data_files::seed_render_config(&dir, super::DEFAULT_RENDER_CONFIG);
        let seeded = std::fs::read_to_string(&file).unwrap();
        assert_eq!(seeded, super::DEFAULT_RENDER_CONFIG);
        assert_eq!(
            crate::wears_logic::parse_value(&seeded, "mode").as_deref(),
            Some("canvas")
        );

        std::fs::write(&file, "mode = off\n").unwrap();
        super::data_files::seed_render_config(&dir, super::DEFAULT_RENDER_CONFIG);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mode = off\n");

        // a file an old version wrote gives way to today's defaults, but not once the player changed it
        let old = include_str!("../data/release-render-0.2.1.txt");
        assert_eq!(crate::wears_logic::parse_value(old, "face_sculpt").as_deref(), Some("off"));
        std::fs::write(&file, old).unwrap();
        super::data_files::seed_render_config(&dir, super::DEFAULT_RENDER_CONFIG);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), super::DEFAULT_RENDER_CONFIG);
        let beta = include_str!("../data/release-render-0.2.4-beta.4.txt");
        assert_eq!(crate::wears_logic::parse_value(beta, "jiggle").as_deref(), Some("off"));
        std::fs::write(&file, beta).unwrap();
        super::data_files::seed_render_config(&dir, super::DEFAULT_RENDER_CONFIG);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), super::DEFAULT_RENDER_CONFIG);
        let changed = format!("{old}studio_key = f6\n");
        std::fs::write(&file, &changed).unwrap();
        super::data_files::seed_render_config(&dir, super::DEFAULT_RENDER_CONFIG);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), changed);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_read_path_prefers_data_dir_then_falls_back_to_mod_dir() {
        let base = std::env::temp_dir().join(format!(
            "vw-dir-test-{}-{}",
            std::process::id(),
            crate::mem::tick_ms()
        ));
        let data_dir = base.join("data");
        let mod_dir = base.join("mod");
        let _ = std::fs::create_dir_all(&data_dir);
        let _ = std::fs::create_dir_all(&mod_dir);

        // Only in mod_dir -> resolves to mod_dir.
        std::fs::write(mod_dir.join("shipped.tsv"), "shipped").unwrap();
        assert_eq!(
            resolve_read_path(Some(&data_dir), Some(&mod_dir), "shipped.tsv"),
            Some(mod_dir.join("shipped.tsv"))
        );

        // Present in both -> data_dir overrides mod_dir.
        std::fs::write(data_dir.join("shipped.tsv"), "override").unwrap();
        assert_eq!(
            resolve_read_path(Some(&data_dir), Some(&mod_dir), "shipped.tsv"),
            Some(data_dir.join("shipped.tsv"))
        );

        // Missing from both -> returns data_dir path.
        assert_eq!(
            resolve_read_path(Some(&data_dir), Some(&mod_dir), "missing.tsv"),
            Some(data_dir.join("missing.tsv"))
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn asset_root_loads_complete_pack_together_and_never_imports_settings_from_mods_root() {
        let base = std::env::temp_dir().join(format!(
            "vw-assets-dir-test-{}-{}",
            std::process::id(),
            crate::mem::tick_ms()
        ));
        let mods_root = base.join("mods");
        let data_dir = mods_root.join(".pengvin/data/villain-wear");
        let mod_dir = base.join("installed/mods/villain-wear");
        let assets_dir = mods_root.join("villain-wear-assets");
        let legacy_dir = base.join("legacy-saves/villain-wear");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&mod_dir).unwrap();

        let seed_pack = |dir: &std::path::Path| {
            std::fs::create_dir_all(dir.join("villain-wear-meshpatch")).unwrap();
            std::fs::write(dir.join("villain-wear-meshpatch/index.tsv"), "idx\n").unwrap();
            std::fs::write(dir.join("villain-wear-styles.tsv"), "styles\n").unwrap();
        };

        // Stray config in mods_root is never imported by resolve_read_path.
        std::fs::write(mods_root.join("villain-wear-render.txt"), "mode = off\n").unwrap();
        assert_eq!(
            resolve_read_path(Some(&data_dir), Some(&mod_dir), "villain-wear-render.txt"),
            Some(data_dir.join("villain-wear-render.txt"))
        );

        // Partial pack in mods_root (only styles, no meshpatch index) is ignored.
        std::fs::write(mods_root.join("villain-wear-styles.tsv"), "partial\n").unwrap();
        assert_eq!(
            asset_root_with_legacy(&data_dir, Some(&mod_dir), mods_root_from_data_dir(&data_dir), Some(&legacy_dir)),
            data_dir
        );

        // Complete pack in legacy saves is picked up when absent from data/mod/mods_root.
        seed_pack(&legacy_dir);
        assert_eq!(
            asset_root_with_legacy(&data_dir, Some(&mod_dir), mods_root_from_data_dir(&data_dir), Some(&legacy_dir)),
            legacy_dir
        );

        // Complete pack in <mods_root>/villain-wear-assets/ beats legacy saves.
        seed_pack(&assets_dir);
        assert_eq!(
            asset_root_with_legacy(&data_dir, Some(&mod_dir), mods_root_from_data_dir(&data_dir), Some(&legacy_dir)),
            assets_dir
        );

        // Complete pack directly in <mods_root>/ beats villain-wear-assets/.
        seed_pack(&mods_root);
        assert_eq!(
            asset_root_with_legacy(&data_dir, Some(&mod_dir), mods_root_from_data_dir(&data_dir), Some(&legacy_dir)),
            mods_root
        );

        // Complete pack in data_dir takes highest precedence.
        seed_pack(&data_dir);
        assert_eq!(
            asset_root_with_legacy(&data_dir, Some(&mod_dir), mods_root_from_data_dir(&data_dir), Some(&legacy_dir)),
            data_dir
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod version_tests {
    #[test]
    fn the_logged_version_is_the_mod_toml_version() {
        let toml = include_str!("../mod.toml");
        let v = toml.lines().find_map(|l| l.strip_prefix("version = ")).map(|v| v.trim().trim_matches('"'));
        assert_eq!(v, Some(env!("CARGO_PKG_VERSION")), "bump Cargo.toml and mod.toml together");
        assert!(super::VERSION.starts_with(env!("CARGO_PKG_VERSION")));
    }
}

#[cfg(test)]
mod makeup_catalog_tests {
    /// Owner 12-17: Makeup cards that were the game's look ids (BuildItemKey refused the zeroed key, takeover_single_failed,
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
        assert!(makeup.len() >= 103, "Makeup chip shrank to {}", makeup.len());
        // owner 12-17: every full-face record the salon offers is listed (Full Face 06-38 had no names anywhere)
        for rec in ["0098fa35", "44325839", "f5d2e585"] {
            assert!(ids.contains(&rec), "full-face record {rec} missing from Makeup");
        }
    }
}

#[cfg(test)]
mod unload_parity_tests {
    /// 12-19 audit: the PengVIn shutdown skipped mesh_patch/add_items/pack_hold/world_freeze/preview_copy unloads the
    /// Windows detach path runs, so a Linux unload left patched strand/vertex bytes and a detached twin record in the
    /// title. Every `<module>::unload()` the Windows detach calls must also be called by the Linux shutdown (or be
    /// listed here as a platform-only module).
    #[test]
    fn linux_shutdown_unloads_every_module_the_windows_detach_unloads() {
        // iris_native, tex_native: the Windows engine texture backends (Linux draws through PengVIn's texture_override)
        const WINDOWS_ONLY: &[&str] = &["iris_native", "tex_native"];
        let unloads = |src: &str| -> Vec<String> {
            src.lines()
                .map(str::trim)
                // mat_override::shutdown() stops its worker and then calls its own unload()
                .filter_map(|l| l.strip_suffix("::unload();").or_else(|| l.strip_suffix("::shutdown();").filter(|m| *m == "mat_override")))
                .map(|m| m.rsplit("::").next().unwrap_or(m).to_string())
                .collect()
        };
        let win = include_str!("../windows/src/lib.rs");
        let detach = &win[win.find("DLL_PROCESS_DETACH").expect("windows detach path")..];
        let linux = include_str!("lib.rs");
        let shutdown = &linux[linux.find("fn shutdown(&self)").expect("linux shutdown")..];
        let shutdown = &shutdown[..shutdown.find("\n    }\n").expect("end of shutdown")];
        let win_list = unloads(detach);
        let linux_list = unloads(shutdown);
        for m in &win_list {
            if WINDOWS_ONLY.contains(&m.as_str()) {
                continue;
            }
            assert!(linux_list.contains(m), "Linux shutdown does not call {m}::unload() (Windows detach does)");
        }
        for m in &linux_list {
            assert!(win_list.contains(m), "Windows detach does not call {m}::unload() (Linux shutdown does)");
        }
    }
}
