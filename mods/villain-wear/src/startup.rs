//! Feature start-up shared by both builds: run once the title's image is found and the render config is read.
//! Each backend decides only where its files live and whether an external Protagonist Swap is loaded.

use std::path::Path;
use std::sync::atomic::Ordering;

use crate::log;
#[cfg(feature = "testkit")]
use crate::wears_logic;

/// The last `on`/`off` (`1`/`0`, `true`/`false`, `yes`/`no`) any of `keys` is given; on when none is.
pub(crate) fn swap_flag(cfg: &str, keys: &[&str]) -> bool {
    let mut enabled = true;
    for raw in cfg.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if !keys.iter().any(|key| k.trim().eq_ignore_ascii_case(key)) {
            continue;
        }
        match v.trim().to_ascii_lowercase().as_str() {
            "off" | "0" | "false" | "no" => enabled = false,
            "on" | "1" | "true" | "yes" => enabled = true,
            _ => {}
        }
    }
    enabled
}

/// Configures every feature from `cfg`. `swap_dll_loaded`: an external Protagonist Swap is loaded alongside, so the
/// built-in one stays off. `builtin_swap_on`: the config allows the built-in one. `data_dir`: where its files live.
pub(crate) fn configure_features(game: usize, cfg: &str, frame_hook_on: bool, swap_dll_loaded: bool, builtin_swap_on: bool, data_dir: Option<&Path>) {
    for (line, key) in crate::config_audit_logic::unknown_keys(cfg) {
        log(&format!("villain-wear-render.txt line {line}: unknown key `{key}` (typo or an older build's key); ignored"));
    }
    crate::mask_texture::configure(cfg);
    crate::eye_colour::configure(cfg);
    crate::body_split::init();
    // NPC style kits as items (ExtendedShops' NPC list; item_tables.rs); npc_items = on|off, default on
    if swap_flag(cfg, &["npc_items"]) {
        crate::item_tables::install(game);
    }
    crate::garment_studio_logic::configure(cfg);
    crate::fur_copies::configure(game, cfg);
    crate::truekeys_compat::configure(game, cfg);
    crate::probe_live::configure(game, cfg, frame_hook_on);
    // hooks of the studio camera and the face sculpt are placed now, with the title still starting: placed at the first
    // menu opening they held the script thread 83 ms and 43 ms (owner 12-18)
    crate::section_cam::place_early(game);
    crate::face_sculpt::place_early(game);
    crate::lead_inventory::place_early(game);
    crate::tattoo_stack::place_early(game);
    // the testkit's card capture (findings/CI), photo session and test suite; a player build has none
    crate::capture::configure(cfg);
    crate::capture::test_configure(cfg);
    // time scale and weather held while card captures run (findings/CV-world-freeze.md); world_freeze = off|capture|menu
    crate::world_freeze::configure(cfg);
    // do not disturb while the menu is open or a photo session runs (dnd.rs); menu_do_not_disturb = on|off, default on
    crate::dnd::configure(cfg);
    // the preview copy is kept between menu opens (owner 12-11); preview_copy_keep = on|off, default on
    crate::preview_copy::configure_keep(cfg);
    // tattoos on a separate Mandy copy (owner 12-11, option A); parlor_model = mandy|lucia, default mandy
    crate::parlor::configure(cfg);
    // furry items make nearby predators attack (findings/CP-furry-predators.md); furry_aggro = on|off, default off
    crate::furry_aggro::configure(cfg);
    // fur makes NPCs and police hostile (findings/DL-fur-hostility.md); furry_hostility = on|off, default on
    crate::fur_hostility::configure(cfg);
    // while the menu is open, ambient people nearby are calmed and frozen, given back on close (owner run 38)
    crate::menu_calm::configure(cfg);
    // the title's own dressing of the played character keeps the worn look (dress_gate.rs); dress_gate = on|off, default on
    crate::dress_gate::configure(cfg);
    // Protagonist Swap built in (pswap, owner 12-12): on unless an external one is loaded or the config says off
    let mut external = swap_dll_loaded;
    if !external && builtin_swap_on {
        if let Some(dir) = data_dir {
            external = crate::pswap::start(dir.to_path_buf(), game);
            log(if external {
                "look swap: another mod swaps the leads (Protagonist Swap); the built-in swap and looks put back by themselves stay off"
            } else {
                "look swap: Protagonist Swap 2.2 built in (its settings in villain-wear-settings.txt, its log here)"
            });
        }
    }
    crate::data_files::EXTERNAL_SWAP.store(external, Ordering::Relaxed);
    let builtin_swap = !external && builtin_swap_on;
    let swap_loaded = external || builtin_swap;
    // our own appearance swap (owner 12-11; findings/DV-appearance-swap.md); off while Protagonist Swap is on
    crate::appearance::configure(cfg, swap_loaded, builtin_swap);
    crate::story_body::configure(cfg);
    // story cast: worn the Protagonist Swap way, only NPCs change model (owner 12-12)
    crate::PROTAG_SWAP_LOADED.store(swap_loaded, Ordering::Relaxed);
    let file = cac_core::story_cast::FILE;
    match crate::read_beside(file, 1 << 20) {
        Some(Ok(text)) => {
            let (c, bad) = cac_core::story_cast::StoryCast::parse(&text);
            log(&format!("story cast: {} characters from {file} ({bad} bad lines)", c.len()));
            let _ = crate::STORY_CAST.set(c);
        }
        Some(Err(e)) => log(&format!("story cast: {file} not read ({e}); every model changes model")),
        None => log(&format!("story cast: no {file}; every model changes model")),
    }
    // read-only state sampler (testkit)
    #[cfg(feature = "testkit")]
    if wears_logic::parse_flag(cfg, "probe") {
        crate::probe::start(game);
    }
    // gate feed: read-only signals to StudioWorld's loading decisions, logged; off unless asked for (testkit only)
    #[cfg(feature = "testkit")]
    if wears_logic::parse_flag(cfg, "gate_feed") {
        crate::gate_feed::start(game);
    }
    // studio adapter: read-only World adapter pumping StudioWorld (writes disabled, never opens); off unless asked for (testkit only)
    #[cfg(feature = "testkit")]
    if wears_logic::parse_flag(cfg, "studio_adapter") {
        crate::gate_feed::start_adapter(game);
    }
}

/// Attaches the script-thread host unless `script_host = off`.
pub(crate) fn start_script_host(game: usize, cfg: &str) {
    let off = cfg.lines().any(|line| {
        let line = line.split('#').next().unwrap_or("").trim();
        line.split_once('=').is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("script_host") && v.trim().eq_ignore_ascii_case("off"))
    });
    if off {
        log("vise_link: script host off (script_host = off in villain-wear-render.txt)");
    } else {
        crate::vise_link::configure_skip(cfg);
        crate::vise_link::install_native_host(game);
    }
}

/// Whether a loaded module's file is Protagonist Swap, under any name: its menu's window class is in no other
/// module (the built-in copy has no menu of its own).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_protag_swap_image(file: &[u8]) -> bool {
    // kept reversed, so no build of this mod (a stale copy beside it included) carries the marker itself
    let mark: Vec<u8> = b"uneMpawStsinogatorP".iter().rev().copied().collect();
    file.windows(mark.len()).any(|w| w == mark.as_slice())
}

/// Runs `step` (attempt number from 0) up to `tries` times, calling `pause` between attempts, until it gives a value.
/// `pause` returns false to stop early (the DLL is being unloaded). Used for the external Protagonist Swap re-scan and
/// the module snapshot retry.
pub(crate) fn retry_until<T>(tries: usize, mut step: impl FnMut(usize) -> Option<T>, mut pause: impl FnMut() -> bool) -> Option<T> {
    for i in 0..tries {
        if let Some(v) = step(i) {
            return Some(v);
        }
        if i + 1 < tries && !pause() {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{is_protag_swap_image, retry_until, swap_flag};

    #[test]
    fn retry_finds_on_third_attempt_and_stops_there() {
        let (mut calls, mut pauses) = (0, 0);
        let got = retry_until(10, |i| { calls += 1; (i == 2).then_some("dll") }, || { pauses += 1; true });
        assert_eq!(got, Some("dll"));
        assert_eq!((calls, pauses), (3, 2));
    }

    #[test]
    fn retry_gives_up_after_tries_or_when_pause_refuses() {
        let mut calls = 0;
        assert_eq!(retry_until::<u8>(4, |_| { calls += 1; None }, || true), None);
        assert_eq!(calls, 4);
        calls = 0;
        assert_eq!(retry_until::<u8>(4, |_| { calls += 1; None }, || false), None);
        assert_eq!(calls, 1);
    }

    #[test]
    fn protagonist_swap_is_known_by_its_contents() {
        assert!(is_protag_swap_image(b"MZ...\0ProtagonistSwapMenu\0Protagonist Swap"));
        assert!(!is_protag_swap_image(b"MZ...protagonist-swap.ini protagonist-swap.log Protagonist Swap 2.2 built in"));
    }

    #[test]
    fn each_key_list_reads_only_its_own_keys() {
        let cfg = "protag_swap = off\n";
        assert!(!swap_flag(cfg, &["protag_swap"]));
        assert!(swap_flag(cfg, &["look_swap"]), "the Windows built-in switch ignores the external DLL's key");
        assert!(!swap_flag("LOOK_SWAP = No # x\n", &["look_swap"]));
        assert!(swap_flag("look_swap = maybe\n", &["look_swap"]), "an unknown value leaves it on");
        assert!(swap_flag("look_swap = off\nlook_swap = yes\n", &["look_swap"]), "the last value wins");
    }
}
