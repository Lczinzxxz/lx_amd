//! The script-thread host shared by both builds: which script thread the features tick in, the save-load
//! teardown, the feature list and `script_host_skip`. Each backend's `vise_link` only attaches to the title's
//! script interpreter (PengVIn script observer, or the Windows interpreter hook) and calls natives.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

pub const MAX_ARGS: usize = 32;
pub const MAX_RETURNS: usize = 4;

const TLS_SCRIPT_THREAD: usize = 0x1478;
const TLS_VM_READY: usize = 0xf48;
/// The script thread's VM state (u8): 1 while it runs.
const THREAD_VM_STATE: usize = 0x10;
/// Frames the pinned script may go without running before another script with a ped task takes its place.
const PIN_STALE_FRAMES: u32 = 30;
/// `ANIMSCENE::_IS_CUTSCENE_PLAYING` (`() -> bool`), polled once per script tick.
const NAT_IS_CUTSCENE_PLAYING: u64 = 0x5729_0336_25ED_A6F2;
const RVA_PLAYER_PED: usize = 0x0AB5_6E38;

/// True while `ANIMSCENE::_IS_CUTSCENE_PLAYING` reports an active cutscene (false when detached or save-loading).
pub static CUTSCENE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Latest cached cutscene state from the script thread.
pub fn cutscene_playing() -> bool {
    CUTSCENE_ACTIVE.load(Relaxed)
}

fn live_player_model(base: usize) -> u64 {
    if base != 0 {
        if let Some(ped) = crate::mem::u64(base + RVA_PLAYER_PED).map(|v| v as usize).filter(|v| *v >= 0x1_0000) {
            if let Some(rec) = crate::mem::u64(ped + 0x20).map(|v| v as usize).filter(|v| *v >= 0x1_0000) {
                if let Some(m) = crate::mem::u64(rec + 0x60).filter(|m| *m != 0) {
                    crate::coll_dress::set_player_model(m);
                    return m;
                }
            }
        }
    }
    crate::coll_dress::PLAYER_MODEL.load(Relaxed)
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static ATTACHED: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static LAST_FRAME: AtomicU32 = AtomicU32::new(0);
/// The script thread the features tick in, and the frame it last ran.
static PINNED: AtomicUsize = AtomicUsize::new(0);
static PINNED_FRAME: AtomicU32 = AtomicU32::new(0);
/// The frame the preview copy's / model swap's owner script last ticked the features.
static OWNER_FRAME: AtomicU32 = AtomicU32::new(0);
/// The script thread currently executing inside `step` -> `tick()`.
static CURRENT_THREAD: AtomicUsize = AtomicUsize::new(0);
static WAS_SAVE_LOADING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// True on the OS thread that is inside `step` with the features' turn taken.
    static IN_STEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// True only while this OS thread runs the features' turn inside the title's script interpreter, the one
/// place natives may be called from (PengVIn refuses natives elsewhere; the Windows build follows the same rule).
pub(crate) fn on_script_turn() -> bool {
    IN_STEP.with(std::cell::Cell::get)
}

/// Exact script thread pointer currently hosting feature ticks (0 outside script ticks).
pub(crate) fn current_thread() -> usize {
    CURRENT_THREAD.load(Relaxed)
}

/// True while the title has a save-load in progress (`SIG_LOAD == 1`).
pub fn save_loading(base: usize) -> bool {
    base != 0 && crate::mem::u8(base + crate::probe_logic::SIG_LOAD) == Some(1)
}

pub(crate) fn base() -> usize {
    BASE.load(Acquire)
}

pub(crate) fn set_base(game: usize) {
    BASE.store(game, Release);
}

pub fn attached() -> bool {
    ATTACHED.load(Acquire)
}

pub(crate) fn set_attached(on: bool) {
    ATTACHED.store(on, Release);
}

/// One script-thread entry: ticks the features at most once per title frame, inside a script that has a ped task.
/// `tls_block` gives the title TLS block for `thread` (each backend finds it its own way). Returns `true` while
/// another script thread this frame should still be offered, `false` once the features ticked (or nothing to do).
pub(crate) fn step(thread: usize, frame: u32, tls_block: impl FnOnce(usize) -> Option<usize>) -> bool {
    if crate::stopping() {
        return false;
    }
    let base = BASE.load(Acquire);
    if base == 0 {
        CUTSCENE_ACTIVE.store(false, Relaxed);
        return false;
    }
    let loading = save_loading(base);
    let copy_owner = crate::preview_copy::owner_program();
    let swap_owner = crate::model_swap::owner_program();
    let owner = if crate::model_swap::busy() && swap_owner != 0 {
        swap_owner
    } else if copy_owner != 0 {
        copy_owner
    } else {
        swap_owner
    };
    let loading_needs_run = loading && (!WAS_SAVE_LOADING.load(Acquire) || copy_owner != 0);
    if frame == 0 || (frame == LAST_FRAME.load(Relaxed) && !loading_needs_run) {
        return false;
    }
    let pinned = PINNED.load(Relaxed);
    // While a preview copy or model swap stands, its owner script is looked for on every entry;
    // otherwise wait for the pinned script thread this frame.
    if !loading
        && owner == 0
        && pinned != 0
        && pinned != thread
        && frame.wrapping_sub(PINNED_FRAME.load(Relaxed)) < PIN_STALE_FRAMES
    {
        return true;
    }
    if BUSY.swap(true, Acquire) {
        return false;
    }
    struct BusyGuard;
    impl Drop for BusyGuard {
        fn drop(&mut self) {
            IN_STEP.with(|c| c.set(false));
            CURRENT_THREAD.store(0, Relaxed);
            BUSY.store(false, Release);
        }
    }
    let _busy = BusyGuard;
    IN_STEP.with(|c| c.set(true));

    let Some(block) = tls_block(thread) else {
        return true;
    };
    // Any nonzero VM-ready byte counts (the Windows build saw values other than 1).
    if thread < 0x1_0000 || matches!(crate::mem::u8(block + TLS_VM_READY), None | Some(0)) {
        return true;
    }
    if crate::mem::u64(block + TLS_SCRIPT_THREAD) != Some(thread as u64)
        || crate::mem::u8(thread + THREAD_VM_STATE) != Some(1)
    {
        return true;
    }
    let Some((prog, slot)) = crate::preview_copy::current() else {
        return true;
    };
    let was_loading = WAS_SAVE_LOADING.swap(loading, AcqRel);
    if loading {
        CUTSCENE_ACTIVE.store(false, Relaxed);
        if !was_loading {
            crate::log("save_load: releasing holds, copies, and hooks before teardown");
            PINNED.store(0, Relaxed);
            let _ = std::panic::catch_unwind(crate::model_swap::on_save_load);
            if crate::model_swap::ENABLED.load(Relaxed) {
                let _ = std::panic::catch_unwind(crate::model_swap::next_body_at_load);
            }
            crate::probe_logic::reset_lead_session();
            crate::garment_rgb::on_save_load();
            let _ = std::panic::catch_unwind(|| crate::preview_copy::on_save_load(base));
            let _ = std::panic::catch_unwind(crate::appearance::on_save_load);
            let _ = std::panic::catch_unwind(crate::menu_calm::on_save_load);
            let _ = std::panic::catch_unwind(crate::parlor::on_save_load);
            let _ = std::panic::catch_unwind(crate::story_body::on_save_load);
            let _ = std::panic::catch_unwind(crate::anim_wheel::on_save_load);
            let _ = std::panic::catch_unwind(crate::kero_npc::on_save_load);
            let _ = std::panic::catch_unwind(crate::furry_aggro::on_save_load);
            let _ = std::panic::catch_unwind(crate::fur_hostility::on_save_load);
            let _ = std::panic::catch_unwind(crate::walk_style::on_save_load);
            let _ = std::panic::catch_unwind(crate::undress::on_save_load);
            let _ = std::panic::catch_unwind(crate::hair_colour::on_save_load);
            let _ = std::panic::catch_unwind(|| crate::pack_hold::on_save_load(base));
            let _ = std::panic::catch_unwind(crate::mesh_patch::on_save_load);
            let _ = std::panic::catch_unwind(crate::player_wear::forget_base);
            crate::player_wear::on_save_load();
            let _ = std::panic::catch_unwind(crate::mat_override::on_save_load);
            let _ = std::panic::catch_unwind(crate::pswap::wears::on_save_load);
            let _ = std::panic::catch_unwind(crate::section_cam::on_save_load);
            let _ = std::panic::catch_unwind(crate::portrait_refresh::on_save_load);
            let _ = std::panic::catch_unwind(crate::saved_looks::on_save_load);
            crate::world_freeze::CAPTURING.store(false, Relaxed);
            crate::world_freeze::SESSION.store(false, Relaxed);
            let _ = std::panic::catch_unwind(|| crate::world_freeze::tick(false));
            crate::noon::SESSION.store(false, Relaxed);
            let _ = std::panic::catch_unwind(|| crate::noon::tick(false));
            let _ = std::panic::catch_unwind(|| crate::dnd::tick(false));
        } else if copy_owner != 0 {
            let _ = std::panic::catch_unwind(|| crate::preview_copy::on_save_load(base));
        }
        if crate::preview_copy::owner_program() == 0 {
            LAST_FRAME.store(frame, Relaxed);
            return false;
        }
        return true;
    }
    if was_loading {
        let _ = std::panic::catch_unwind(crate::preview_copy::on_save_load_done);
    }
    // The copy's / model swap's peds and hides belong to the script that made them: touched, deleted and shown again
    // only from it. Another script ticks only when the owner has not run for PIN_STALE_FRAMES.
    // copy_owner / swap_owner from the top of `step` still hold: the loading branch above returned already.
    let (owner, want_thread) = if crate::model_swap::busy() && swap_owner != 0 {
        (swap_owner, crate::model_swap::owner_thread())
    } else if copy_owner != 0 {
        (copy_owner, 0)
    } else if swap_owner != 0 {
        (swap_owner, crate::model_swap::owner_thread())
    } else {
        (0, 0)
    };
    if owner != 0
        && (prog != owner || (want_thread != 0 && thread != want_thread))
        && frame.wrapping_sub(OWNER_FRAME.load(Relaxed)) < PIN_STALE_FRAMES
    {
        return true;
    }
    if owner != 0 && prog == owner && (want_thread == 0 || thread == want_thread) {
        OWNER_FRAME.store(frame, Relaxed);
    } else if !crate::preview_copy::has_ped_task(prog) {
        return true;
    }
    if pinned != thread {
        PINNED.store(thread, Relaxed);
        crate::log(&format!(
            "vise_link: features tick inside script thread {thread:#x} (program {prog:#x}, ped task)"
        ));
    }
    PINNED_FRAME.store(frame, Relaxed);
    LAST_FRAME.store(frame, Relaxed);
    CURRENT_THREAD.store(thread, Relaxed);
    crate::preview_copy::set_frame_current(Some((prog, slot)));
    tick();
    crate::preview_copy::set_frame_current(None);
    false
}

/// The script-thread features, by name, in tick order.
const FEATURES: &[(&str, fn())] = &[
    ("model_swap", crate::model_swap::tick),
    ("preview_copy", crate::preview_copy::tick),
    ("outfits", crate::outfits::tick),
    ("body_shape", crate::body_shape::tick),
    ("face_sculpt", crate::face_sculpt::tick),
    ("hair_colour", crate::hair_colour::tick),
    ("skin_tone", crate::skin_tone::tick),
    ("walk_style", crate::walk_style::tick),
    ("body_presets", crate::body_presets::tick),
    #[cfg(feature = "testkit")]
    ("fur_capture", crate::fur_capture::tick),
    ("player_wear", crate::player_wear::tick),
    ("kero_npc", crate::kero_npc::tick),
    #[cfg(feature = "testkit")]
    ("card_player", crate::card_player::tick),
    ("appearance", crate::appearance::tick),
    ("story_body", crate::story_body::tick),
    ("undress", crate::undress::tick),
    ("body_split", crate::body_split::tick),
    ("appearance_ops", crate::appearance_ops::tick),
    ("furry_aggro", crate::furry_aggro::tick),
    ("fur_hostility", crate::fur_hostility::tick),
    ("menu_calm", crate::menu_calm::tick),
    ("vehicle_gate", crate::vehicle_gate::tick),
    ("mask_vignette", crate::mask_vignette::tick),
    ("fur_copies", crate::fur_copies::tick),
    ("add_items", crate::add_items::tick),
    ("garment_studio", crate::garment_studio_logic::tick),
    ("npc_items", crate::item_tables::tick),
    ("pack_hold", crate::pack_hold::tick),
    ("mesh_patch", crate::mesh_patch::tick),
    ("minimap_zoom", crate::minimap_zoom::tick),
    #[cfg(feature = "testkit")]
    ("photo_spot", crate::photo_spot::tick),
    ("anim_wheel", crate::anim_wheel::tick),
    ("noon", || crate::noon::tick(crate::preview_copy::WANT.load(Relaxed))),
    ("world_freeze", || crate::world_freeze::tick(crate::preview_copy::WANT.load(Relaxed))),
    ("dnd", || crate::dnd::tick(crate::preview_copy::WANT.load(Relaxed))),
    #[cfg(feature = "testkit")]
    ("shop_cam_log", crate::shop_cam_log::tick),
    #[cfg(feature = "testkit")]
    ("native_trace", crate::native_trace::tick),
    ("section_cam", || crate::section_cam::tick(crate::preview_copy::base(), crate::preview_copy::target())),
    ("portrait_refresh", crate::portrait_refresh::tick),
    ("saved_looks", crate::saved_looks::tick),
    ("restore_points", crate::restore_points::tick),
    ("key_binds", crate::key_binds::tick),
    ("wardrobe_save", crate::wardrobe_save::tick),
    ("grillz", crate::grillz::tick),
    #[cfg(not(target_os = "linux"))]
    ("iris_native", crate::platform::iris::tick),
    #[cfg(not(target_os = "linux"))]
    ("tex_native", crate::platform::tex::tick),
    ("garment_rgb", crate::garment_rgb::tick),
    ("mat_override", crate::mat_override::tick),
    ("face_mesh", crate::face_mesh::tick),
    ("truekeys_compat", crate::truekeys_compat::tick),
];

/// Bit i set: FEATURES[i] is skipped (`script_host_skip = name,name` in villain-wear-render.txt).
static SKIP: AtomicU64 = AtomicU64::new(0);
static SLOW_SAID: AtomicU64 = AtomicU64::new(0);

/// Reads `script_host_skip`; `all` skips every feature (the observer alone runs).
pub fn configure_skip(cfg: &str) {
    let mut skip = 0u64;
    for line in cfg.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if !k.trim().eq_ignore_ascii_case("script_host_skip") {
            continue;
        }
        for name in v.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            match FEATURES.iter().position(|(n, _)| n.eq_ignore_ascii_case(name)) {
                Some(i) => skip |= 1u64 << i,
                None if name.eq_ignore_ascii_case("all") => skip = u64::MAX,
                None => crate::log(&format!("vise_link: script_host_skip: no feature `{name}`")),
            }
        }
    }
    if skip != 0 {
        let names: Vec<&str> = FEATURES
            .iter()
            .enumerate()
            .filter(|(i, _)| skip & (1u64 << i) != 0)
            .map(|(_, (n, _))| *n)
            .collect();
        crate::log(&format!("vise_link: skipping {}", names.join(",")));
    }
    SKIP.store(skip, Relaxed);
}

/// Monotonic script-tick sequence number used to memoize per-tick native queries like `body_shape::blocked`.
static TICK_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn tick_seq() -> u64 {
    TICK_SEQ.load(Relaxed)
}

pub(crate) fn tick() {
    TICK_SEQ.fetch_add(1, Relaxed);
    let base = BASE.load(Acquire);
    if base != 0 && !save_loading(base) {
        let cs = crate::vise_link::invoke(NAT_IS_CUTSCENE_PLAYING, &[]).is_some_and(|r| r[0] & 1 != 0);
        CUTSCENE_ACTIVE.store(cs, Relaxed);
        let pm = live_player_model(base);
        if pm != 0 {
            let _ = std::panic::catch_unwind(|| {
                crate::eye_colour::sync_live_player(pm);
                crate::addon_host::panels_sync_live_player(pm);
            });
        }
    } else {
        CUTSCENE_ACTIVE.store(false, Relaxed);
    }
    let skip = SKIP.load(Relaxed);
    if SLOW_SAID.load(Relaxed) < 40 {
        let mut prev = std::time::Instant::now();
        for (i, &(name, feature)) in FEATURES.iter().enumerate() {
            if skip & (1u64 << i) == 0 {
                let _ = std::panic::catch_unwind(feature);
                let now = std::time::Instant::now();
                let ms = now.saturating_duration_since(prev).as_millis() as u32;
                prev = now;
                if ms >= 20 && SLOW_SAID.fetch_add(1, Relaxed) < 40 {
                    crate::log(&format!("vise_link: {name} held the script thread {ms} ms"));
                }
            }
        }
    } else {
        for (i, &(_, feature)) in FEATURES.iter().enumerate() {
            if skip & (1u64 << i) == 0 {
                let _ = std::panic::catch_unwind(feature);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn skip_names_features_case_blind_and_all_skips_everything() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        configure_skip("script_host_skip = Grillz, face_mesh # comment\n");
        let bits = SKIP.load(Relaxed);
        let at = |n: &str| FEATURES.iter().position(|(f, _)| *f == n).unwrap();
        assert_eq!(bits, (1u64 << at("grillz")) | (1u64 << at("face_mesh")));
        configure_skip("script_host_skip = all");
        assert_eq!(SKIP.load(Relaxed), u64::MAX);
        configure_skip("other = 1");
        assert_eq!(SKIP.load(Relaxed), 0);
    }

    #[test]
    fn the_feature_list_fits_the_skip_mask_and_names_are_unique() {
        assert!(FEATURES.len() <= 64);
        let mut names: Vec<&str> = FEATURES.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), FEATURES.len());
    }

    #[test]
    fn nothing_ticks_before_the_title_base_is_known() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if base() != 0 {
            return;
        }
        assert!(!step(0x2_0000, 5, |_| panic!("no TLS lookup without a base")));
        assert!(!cutscene_playing());
    }

    #[test]
    fn natives_may_run_only_on_the_thread_inside_the_step() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let old = base();
        // an unmapped base: every title read inside the step fails, so it stops at the TLS lookup
        set_base(0x7f00_dead_0000);
        assert!(!on_script_turn());
        let mut seen = None;
        assert!(step(0x2_0000, LAST_FRAME.load(Relaxed).wrapping_add(7) | 1, |_| {
            seen = Some((on_script_turn(), std::thread::spawn(on_script_turn).join().unwrap()));
            None
        }));
        assert_eq!(seen, Some((true, false)), "on the step's thread only");
        assert!(!on_script_turn(), "cleared when the step returns");
        set_base(old);
    }
}
